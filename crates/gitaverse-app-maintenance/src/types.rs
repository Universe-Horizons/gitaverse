//! Records of the maintenance service: tasks, options, per-task results and the report (port of
//! `maintenance/types.ts`). Plain, immutable, JSON-serialisable data: the command parameters and
//! results cross the command registry as JSON, so every type survives a JSON round trip and
//! serialises exactly as the TypeScript objects (camelCase keys, absent optionals omitted).

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use gitaverse_kernel::{AppError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tasks::invalid;

/// One maintenance task (TS `MaintenanceTask`). The serialised names are the TS strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MaintenanceTask {
    /// `git maintenance run` (the tasks git's own configuration enables). TS `'maintenance'`.
    #[serde(rename = "maintenance")]
    Maintenance,
    /// `git gc [--prune=<expiry>] [--auto]`. TS `'gc'`.
    #[serde(rename = "gc")]
    Gc,
    /// `git commit-graph write --reachable [--changed-paths]`. TS `'commit-graph'`.
    #[serde(rename = "commit-graph")]
    CommitGraph,
    /// `git lfs prune`. TS `'lfs-prune'`.
    #[serde(rename = "lfs-prune")]
    LfsPrune,
}

/// Every maintenance task, in the canonical order they run (TS `maintenanceTasks`; see
/// [`normalize_tasks`](crate::normalize_tasks)).
pub const MAINTENANCE_TASKS: [MaintenanceTask; 4] = [
    MaintenanceTask::Maintenance,
    MaintenanceTask::Gc,
    MaintenanceTask::CommitGraph,
    MaintenanceTask::LfsPrune,
];

impl MaintenanceTask {
    /// The TS string (`gc`, `commit-graph`, ...).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Maintenance => "maintenance",
            Self::Gc => "gc",
            Self::CommitGraph => "commit-graph",
            Self::LfsPrune => "lfs-prune",
        }
    }

    /// The position in [`MAINTENANCE_TASKS`] (the canonical order).
    pub const fn rank(self) -> usize {
        match self {
            Self::Maintenance => 0,
            Self::Gc => 1,
            Self::CommitGraph => 2,
            Self::LfsPrune => 3,
        }
    }
}

impl fmt::Display for MaintenanceTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MaintenanceTask {
    type Err = AppError;

    /// Parses an unchecked task name (the API boundary; TS `normalizeTasks` widened its input to
    /// `string` for the same reason).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`maintenance.unknownTask`, `details.task` the JSON-quoted name) for
    /// anything but the four TS names.
    fn from_str(s: &str) -> Result<Self, AppError> {
        MAINTENANCE_TASKS
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| {
                let quoted = serde_json::to_string(s).unwrap_or_default();
                invalid(
                    "maintenance.unknownTask",
                    "This maintenance task is not known.",
                )
                .with_detail("task", quoted)
            })
    }
}

/// Options of the `gc` task (TS `MaintenanceOptions['gc']`, a `.strict()` zod object).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaintenanceGcOptions {
    /// Expiry for unreachable objects: `now`, `never` or `<n>.<unit>.ago` (git's approxidate
    /// subset, see [`is_valid_prune`](crate::is_valid_prune)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prune: Option<String>,
    /// Only when git thinks it is worth it (`gc --auto`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
}

/// Options of the `commit-graph` task (TS `MaintenanceOptions['commitGraph']`, `.strict()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaintenanceCommitGraphOptions {
    /// Write changed-path Bloom filters (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_paths: Option<bool>,
}

/// Options of the tasks (TS `MaintenanceOptions`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaintenanceOptions {
    /// Options of `gc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gc: Option<MaintenanceGcOptions>,
    /// Options of the commit-graph write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_graph: Option<MaintenanceCommitGraphOptions>,
}

/// Parameters of the `maintenance.run` command (TS `MaintenanceRunParams`, which extends
/// `MaintenanceOptions`; the zod schema is `.strict()`, hence `deny_unknown_fields`). Validation
/// beyond the structure is [`validate_maintenance_params`](crate::validate_maintenance_params).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaintenanceRunParams {
    /// The tasks to run (1 to 16 entries).
    pub tasks: Vec<MaintenanceTask>,
    /// Options of `gc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gc: Option<MaintenanceGcOptions>,
    /// Options of the commit-graph write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_graph: Option<MaintenanceCommitGraphOptions>,
}

impl MaintenanceRunParams {
    /// Parameters running `tasks` with default options.
    pub fn new(tasks: impl Into<Vec<MaintenanceTask>>) -> Self {
        Self {
            tasks: tasks.into(),
            gc: None,
            commit_graph: None,
        }
    }

    /// The task options of these parameters.
    pub fn options(&self) -> MaintenanceOptions {
        MaintenanceOptions {
            gc: self.gc.clone(),
            commit_graph: self.commit_graph,
        }
    }
}

/// Why a task did not run (TS `SkipReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkipReason {
    /// The engine or the host does not provide the task.
    Unsupported,
    /// The commit-graph of a shallow repository (git ignores it).
    Shallow,
    /// The run was cancelled before the task.
    Cancelled,
}

/// The outcome of one task (TS `TaskResult['status']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaintenanceTaskStatus {
    /// The task ran.
    Done,
    /// The task failed (see [`TaskResult::error`]).
    Failed,
    /// The task did not run (see [`TaskResult::reason`]).
    Skipped,
}

/// The error of a failed task as report data (TS `TaskResult['error']`); the message is
/// redacted and bounded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceTaskError {
    /// The error code.
    pub code: ErrorCode,
    /// The message key.
    pub key: String,
    /// The redacted English message (at most 500 characters).
    pub message: String,
}

/// The outcome of one task (TS `TaskResult`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskResult {
    /// The task.
    pub task: MaintenanceTask,
    /// What happened.
    pub status: MaintenanceTaskStatus,
    /// How long it took, in milliseconds.
    pub duration_ms: u64,
    /// Set when `status` is `skipped`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<SkipReason>,
    /// Set when `status` is `failed`; redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<MaintenanceTaskError>,
    /// Task-specific facts (`present` and `changedPaths` after a commit-graph write, `pruned`
    /// for LFS): strings, numbers or booleans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<BTreeMap<String, Value>>,
}

impl TaskResult {
    /// A result of `task` with `status`, no reason, error or details.
    pub fn new(task: MaintenanceTask, status: MaintenanceTaskStatus, duration_ms: u64) -> Self {
        Self {
            task,
            status,
            duration_ms,
            reason: None,
            error: None,
            details: None,
        }
    }
}

/// The overall outcome of a run (TS `MaintenanceStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MaintenanceStatus {
    /// Every task that could run, ran.
    #[serde(rename = "ok")]
    Ok,
    /// Some tasks failed, some succeeded.
    #[serde(rename = "partial")]
    Partial,
    /// Tasks failed and none succeeded.
    #[serde(rename = "failed")]
    Failed,
    /// Every task was skipped (not supported here).
    #[serde(rename = "nothingToDo")]
    NothingToDo,
    /// Cancelled; tasks not reached are `skipped` with reason `cancelled`.
    #[serde(rename = "cancelled")]
    Cancelled,
}

/// Result of `MaintenanceService::run` (TS `MaintenanceReport`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceReport {
    /// The overall outcome.
    pub status: MaintenanceStatus,
    /// One entry per requested task, in execution order.
    pub tasks: Vec<TaskResult>,
    /// How long the run took, in milliseconds.
    pub duration_ms: u64,
    /// Bytes in the object store before, when it could be measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objects_bytes_before: Option<u64>,
    /// Bytes in the object store after, when it could be measured before and after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objects_bytes_after: Option<u64>,
}

/// The command type of a maintenance run (TS `maintenanceCommandKind`).
pub const MAINTENANCE_COMMAND_KIND: &str = "maintenance.run";
