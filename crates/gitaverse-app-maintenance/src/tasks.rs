//! Pure parts of the maintenance service: task selection, option validation, report assembly
//! (port of `maintenance/tasks.ts`).

use gitaverse_app_commands::ParamIssue;
use gitaverse_kernel::{AppError, DetailValue, ErrorCode, Message, Result};
use serde_json::Value;

use crate::sanitize::{redact_string, utf16_prefix};
use crate::types::{
    MAINTENANCE_TASKS, MaintenanceOptions, MaintenanceRunParams, MaintenanceStatus,
    MaintenanceTask, MaintenanceTaskError, MaintenanceTaskStatus, TaskResult,
};

/// A `maintenance.*` `InvalidArgument` (TS `invalid`).
pub(crate) fn invalid(key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, Message::new(key, fallback))
}

/// The selected tasks in the order they run: `maintenance` first (git's own housekeeping),
/// then `gc` (repacks), then the commit-graph (so it describes the repacked store), then LFS
/// pruning. Duplicates collapse.
///
/// # Errors
///
/// `InvalidArgument` (`maintenance.noTasks`) for an empty selection. Unknown task names are
/// rejected where they are parsed ([`MaintenanceTask`]'s `FromStr`, `maintenance.unknownTask`).
pub fn normalize_tasks(tasks: &[MaintenanceTask]) -> Result<Vec<MaintenanceTask>> {
    if tasks.is_empty() {
        return Err(invalid(
            "maintenance.noTasks",
            "Choose at least one maintenance task.",
        ));
    }
    Ok(MAINTENANCE_TASKS
        .into_iter()
        .filter(|t| tasks.contains(t))
        .collect())
}

const PRUNE_UNITS: [&str; 7] = ["second", "minute", "hour", "day", "week", "month", "year"];

/// Whether `s` is a safe `gc --prune` value: `now`, `never`, or `<n>.<unit>[s].ago` with one to
/// six ASCII digits (no option injection; TS regex
/// `^(?:now|never|\d{1,6}\.(?:second|minute|hour|day|week|month|year)s?\.ago)$`).
pub fn is_valid_prune(s: &str) -> bool {
    if s == "now" || s == "never" {
        return true;
    }
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=6).contains(&digits) {
        return false;
    }
    let Some(rest) = s[digits..].strip_prefix('.') else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".ago") else {
        return false;
    };
    let unit = rest.strip_suffix('s').unwrap_or(rest);
    PRUNE_UNITS.contains(&unit)
}

/// Most tasks a parameter list may name (TS `maintenanceTasks.length * 4`).
const MAX_TASK_ENTRIES: usize = MAINTENANCE_TASKS.len() * 4;

/// The checks of the TS zod schema beyond the structure (TS `maintenanceParamsSchema`: the task
/// list has 1 to 16 entries; `gc.prune` passes [`is_valid_prune`]). The structure itself (known
/// task names, no unknown keys, types) is checked by deserialising [`MaintenanceRunParams`].
pub fn validate_maintenance_params(p: &MaintenanceRunParams) -> Vec<ParamIssue> {
    let mut issues = Vec::new();
    if p.tasks.is_empty() {
        issues.push(ParamIssue::new(
            "tasks",
            "Array must contain at least 1 element(s)",
        ));
    }
    if p.tasks.len() > MAX_TASK_ENTRIES {
        issues.push(ParamIssue::new(
            "tasks",
            format!("Array must contain at most {MAX_TASK_ENTRIES} element(s)"),
        ));
    }
    if let Some(prune) = p.gc.as_ref().and_then(|g| g.prune.as_deref())
        && !is_valid_prune(prune)
    {
        issues.push(ParamIssue::new("gc.prune", "now, never or <n>.<unit>.ago"));
    }
    issues
}

/// Validates raw parameters (TS `parseParams`): deserialisation, then
/// [`validate_maintenance_params`].
///
/// # Errors
///
/// `InvalidArgument` (`maintenance.invalidParams`) with at most five `details.issues`
/// (`path: message`).
pub fn parse_maintenance_params(raw: &Value) -> Result<MaintenanceRunParams> {
    let issues = match serde_json::from_value::<MaintenanceRunParams>(raw.clone()) {
        Ok(p) => {
            let issues = validate_maintenance_params(&p);
            if issues.is_empty() {
                return Ok(p);
            }
            issues
        }
        Err(e) => vec![ParamIssue::new("", e.to_string())],
    };
    let issues: Vec<DetailValue> = issues
        .iter()
        .take(5)
        .map(|i| DetailValue::from(format!("{}: {}", i.path, i.message)))
        .collect();
    Err(invalid(
        "maintenance.invalidParams",
        "These maintenance options are not valid.",
    )
    .with_detail("issues", DetailValue::List(issues)))
}

/// Longest failure message kept in a report, in UTF-16 code units (TS `.slice(0, 500)`).
const MAX_FAILURE_MESSAGE: usize = 500;

/// The error of a failed task as report data: code, key and the redacted message, bounded.
pub(crate) fn describe_failure(e: &AppError) -> MaintenanceTaskError {
    let redacted = redact_string(&e.message().fallback);
    MaintenanceTaskError {
        code: e.code(),
        key: e.message().key.to_owned(),
        message: utf16_prefix(&redacted, MAX_FAILURE_MESSAGE).0.to_owned(),
    }
}

/// The overall status of `results`: `cancelled` when cancelled, else `partial` or `failed` when
/// a task failed (depending on whether one succeeded), else `ok` when one ran, else
/// `nothingToDo`.
pub fn overall_status(results: &[TaskResult], cancelled: bool) -> MaintenanceStatus {
    if cancelled {
        return MaintenanceStatus::Cancelled;
    }
    let done = results
        .iter()
        .filter(|r| r.status == MaintenanceTaskStatus::Done)
        .count();
    let failed = results
        .iter()
        .filter(|r| r.status == MaintenanceTaskStatus::Failed)
        .count();
    match (failed > 0, done > 0) {
        (true, true) => MaintenanceStatus::Partial,
        (true, false) => MaintenanceStatus::Failed,
        (false, true) => MaintenanceStatus::Ok,
        (false, false) => MaintenanceStatus::NothingToDo,
    }
}

/// Task options with their defaults resolved (TS `resolveOptions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedMaintenanceOptions {
    pub(crate) prune: Option<String>,
    pub(crate) auto: bool,
    pub(crate) changed_paths: bool,
}

/// Option defaults, resolved: no prune expiry, `auto` false, changed paths true.
pub(crate) fn resolve_options(o: &MaintenanceOptions) -> ResolvedMaintenanceOptions {
    ResolvedMaintenanceOptions {
        prune: o.gc.as_ref().and_then(|g| g.prune.clone()),
        auto: o.gc.as_ref().and_then(|g| g.auto).unwrap_or(false),
        changed_paths: o.commit_graph.and_then(|c| c.changed_paths).unwrap_or(true),
    }
}
