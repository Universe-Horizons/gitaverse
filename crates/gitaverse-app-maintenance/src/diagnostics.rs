//! Diagnostics export (F-148; port of `maintenance/diagnostics.ts`): a redacted, bounded,
//! JSON-safe bundle of the recent log records (ring buffer), the host's health checks
//! (`doctor`), the process scheduler and resource governor statistics and a summary of the open
//! repositories. Everything passes through [`sanitize`](crate::sanitize): secrets and
//! credential URLs are redacted, the home directory becomes `~`, sizes are capped. A source that
//! fails is reported in `warnings` and never fails the export.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_session::{RepositorySession, SessionVisibility};
use gitaverse_domain::{RepoPath, RepositoryInfo};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, LOG_LEVELS, LogLevel, LogRecord, Message, Result,
    TimerSource,
};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::sanitize::{Safe, SanitizeOptions, sanitize, sanitize_serialize};

/// The bundle format version; bumped when its shape changes incompatibly (TS
/// `diagnosticsSchemaVersion`).
pub const DIAGNOSTICS_SCHEMA_VERSION: u32 = 1;

/// One health check (shape of the host's `DoctorCheck`; TS `DiagnosticsCheck`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiagnosticsCheck {
    /// The check id (`git`, `credentials`, ...).
    pub id: String,
    /// Whether it passed.
    pub ok: bool,
    /// A message (any JSON).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Value>,
    /// Details (any JSON).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

/// A statistics source (TS `StatsSource`, a `stats` member or method of a `ProcessScheduler`,
/// `ResourceGovernor`, ...): returns the statistics as JSON.
pub type StatsSource = Arc<dyn Fn() -> Result<Value> + Send + Sync>;

/// The last log records, oldest first (a `RingBufferSink` snapshot).
pub type LogSnapshotSource = Arc<dyn Fn() -> Result<Vec<LogRecord>> + Send + Sync>;

/// Host health checks (`doctorChecks`), including the git installation.
pub type DoctorSource =
    Arc<dyn Fn(CallOptions) -> BoxFuture<'static, Result<Vec<DiagnosticsCheck>>> + Send + Sync>;

/// The open sessions (`RepositoryRegistry::list` mapped with [`DiagnosticSession::of`]).
pub type SessionsSource = Arc<dyn Fn() -> Result<Vec<DiagnosticSession>> + Send + Sync>;

/// The parts of a session the export reads (TS `DiagnosticSession`).
#[derive(Debug, Clone, PartialEq)]
pub struct DiagnosticSession {
    /// The session id.
    pub id: String,
    /// The repository.
    pub info: RepositoryInfo,
    /// Its visibility.
    pub visibility: SessionVisibility,
    /// Refresh statistics (TS `refresh.stats`), when known.
    pub refresh: Option<Value>,
    /// Cache statistics (TS `caches.stats`), when known.
    pub caches: Option<Value>,
}

impl DiagnosticSession {
    /// The id, repository and visibility of `session`, without statistics (the session's
    /// statistics types are not serialisable; a host that wants them fills `refresh` and
    /// `caches`).
    pub fn of(session: &RepositorySession) -> Self {
        Self {
            id: session.id.as_str().to_owned(),
            info: session.info.clone(),
            visibility: session.visibility(),
            refresh: None,
            caches: None,
        }
    }
}

/// Dependencies of [`DiagnosticsService`] (TS `DiagnosticsDeps`); every source is optional.
#[derive(Clone)]
pub struct DiagnosticsDeps {
    /// `createdAt` (TS `Pick<ClockPort, 'now'>`, milliseconds since the Unix epoch).
    pub clock: Arc<dyn TimerSource>,
    /// The last log records, oldest first.
    pub logs: Option<LogSnapshotSource>,
    /// Host health checks.
    pub doctor: Option<DoctorSource>,
    /// The process scheduler's statistics.
    pub scheduler: Option<StatsSource>,
    /// The resource governor's statistics.
    pub governor: Option<StatsSource>,
    /// The open sessions.
    pub sessions: Option<SessionsSource>,
    /// Application name and version, platform.
    pub app: Option<Map<String, Value>>,
    /// Replaced by `~` everywhere (the user's home directory).
    pub home_dir: Option<String>,
    /// Log records included at most (default 2000, newest kept).
    pub max_log_records: Option<usize>,
}

impl DiagnosticsDeps {
    /// Deps with `clock` only (no source).
    pub fn new(clock: Arc<dyn TimerSource>) -> Self {
        Self {
            clock,
            logs: None,
            doctor: None,
            scheduler: None,
            governor: None,
            sessions: None,
            app: None,
            home_dir: None,
            max_log_records: None,
        }
    }
}

impl fmt::Debug for DiagnosticsDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiagnosticsDeps")
            .field("logs", &self.logs.is_some())
            .field("doctor", &self.doctor.is_some())
            .field("scheduler", &self.scheduler.is_some())
            .field("governor", &self.governor.is_some())
            .field("sessions", &self.sessions.is_some())
            .field("max_log_records", &self.max_log_records)
            .finish_non_exhaustive()
    }
}

/// Options of [`DiagnosticsService::export`] (TS `DiagnosticsOptions`, which extends
/// `CallOptions`).
#[derive(Debug, Clone, Default)]
pub struct DiagnosticsOptions {
    /// Lowest level included (default `debug`).
    pub min_level: Option<LogLevel>,
    /// Overrides the default cap on log records.
    pub max_log_records: Option<usize>,
    /// Leave the logs out (`Some(false)`).
    pub include_logs: Option<bool>,
    /// Cancellation.
    pub call: CallOptions,
}

/// One log record in the bundle (TS `BundleLogRecord`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BundleLogRecord {
    /// Severity.
    pub level: LogLevel,
    /// The sanitised message.
    pub msg: String,
    /// Milliseconds (the subscriber clock), when stamped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<u64>,
    /// The sanitised fields.
    pub fields: Safe,
}

/// The log part of a bundle.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BundleLogs {
    /// Records in the buffer before filtering.
    pub available: usize,
    /// Records in `records`.
    pub included: usize,
    /// The records, oldest first.
    pub records: Vec<BundleLogRecord>,
}

/// The diagnostics bundle (TS `DiagnosticsBundle`). Plain JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsBundle {
    /// [`DIAGNOSTICS_SCHEMA_VERSION`].
    pub schema: u32,
    /// Milliseconds since the Unix epoch.
    pub created_at: u64,
    /// Application facts.
    pub app: Safe,
    /// The log records.
    pub logs: BundleLogs,
    /// The health checks (`[]` without a doctor).
    pub doctor: Safe,
    /// Scheduler statistics (`null` without a source).
    pub scheduler: Safe,
    /// Governor statistics (`null` without a source).
    pub governor: Safe,
    /// One summary per open repository.
    pub repositories: Vec<Safe>,
    /// Sources that could not be read (`<source>: <code>`).
    pub warnings: Vec<String>,
}

const DEFAULT_MAX_LOG_RECORDS: usize = 2000;

fn rank(l: LogLevel) -> usize {
    LOG_LEVELS.iter().position(|x| *x == l).unwrap_or(0)
}

fn millis(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Builds [`DiagnosticsBundle`]s (TS `DiagnosticsService`).
pub struct DiagnosticsService {
    deps: DiagnosticsDeps,
}

impl fmt::Debug for DiagnosticsService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiagnosticsService")
            .field("deps", &self.deps)
            .finish()
    }
}

impl DiagnosticsService {
    /// A service over `deps`.
    pub fn new(deps: DiagnosticsDeps) -> Self {
        Self { deps }
    }

    /// Exports the bundle. Individual sources failing are `warnings` (`<source>: <code>`), not
    /// errors.
    ///
    /// # Errors
    ///
    /// `Cancelled` when `o.call.cancel` is cancelled (before, during or after the doctor runs)
    /// or when the doctor answers `Cancelled`.
    pub async fn export(&self, o: &DiagnosticsOptions) -> Result<DiagnosticsBundle> {
        let d = &self.deps;
        let stopped = || o.call.cancel.is_cancelled();
        if stopped() {
            return Err(AppError::cancelled());
        }
        let opts = SanitizeOptions {
            home: d.home_dir.clone(),
            ..SanitizeOptions::default()
        };
        let clean = |v: &Value| sanitize(v, &opts);
        let mut warnings: Vec<String> = Vec::new();

        // Logs
        let logs = if o.include_logs == Some(false) {
            None
        } else {
            d.logs.as_ref()
        };
        let cap = o
            .max_log_records
            .or(d.max_log_records)
            .unwrap_or(DEFAULT_MAX_LOG_RECORDS);
        let min = rank(o.min_level.unwrap_or(LogLevel::Debug));
        let all: Vec<LogRecord> = match logs.map(|l| l()) {
            None => Vec::new(),
            Some(Ok(records)) => records,
            Some(Err(e)) => {
                warnings.push(format!("logs: {}", e.code().as_str()));
                Vec::new()
            }
        };
        let filtered: Vec<&LogRecord> = all.iter().filter(|r| rank(r.level) >= min).collect();
        let kept = &filtered[filtered.len().saturating_sub(cap)..];
        let records: Vec<BundleLogRecord> = kept
            .iter()
            .map(|r| BundleLogRecord {
                level: r.level,
                msg: match sanitize(&Value::String(r.msg.clone()), &opts) {
                    Value::String(s) => s,
                    _ => String::new(),
                },
                time: r.time.map(millis),
                fields: sanitize_serialize(&r.fields, &opts),
            })
            .collect();

        // Doctor
        let mut doctor: Safe = Value::Array(Vec::new());
        if let Some(source) = &d.doctor {
            let r = source(o.call.clone()).await;
            if stopped() {
                return Err(AppError::cancelled());
            }
            match r {
                Ok(checks) => doctor = sanitize_serialize(&checks, &opts),
                Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
                Err(e) => warnings.push(format!("doctor: {}", e.code().as_str())),
            }
        }

        let mut stats = |name: &str, source: Option<&StatsSource>| -> Safe {
            match source.map(|s| s()) {
                None => Value::Null,
                Some(Ok(v)) => clean(&v),
                Some(Err(e)) => {
                    warnings.push(format!("{name}: {}", e.code().as_str()));
                    Value::Null
                }
            }
        };
        let scheduler = stats("scheduler", d.scheduler.as_ref());
        let governor = stats("governor", d.governor.as_ref());
        let repositories: Vec<Safe> = match d.sessions.as_ref().map(|s| s()) {
            None => Vec::new(),
            Some(Ok(sessions)) => sessions
                .iter()
                .map(|s| {
                    clean(&json!({
                        "id": s.id,
                        "visibility": s.visibility,
                        "bare": s.info.is_bare,
                        "shallow": s.info.is_shallow,
                        "objectFormat": s.info.object_format,
                        "worktree": s.info.worktree.as_ref().map(RepoPath::as_str),
                        "gitDir": s.info.git_dir.as_str(),
                        "refresh": s.refresh,
                        "caches": s.caches,
                    }))
                })
                .collect(),
            Some(Err(e)) => {
                warnings.push(format!("sessions: {}", e.code().as_str()));
                Vec::new()
            }
        };

        if stopped() {
            return Err(AppError::cancelled());
        }
        Ok(DiagnosticsBundle {
            schema: DIAGNOSTICS_SCHEMA_VERSION,
            created_at: millis(d.clock.now()),
            app: clean(&Value::Object(d.app.clone().unwrap_or_default())),
            logs: BundleLogs {
                available: all.len(),
                included: records.len(),
                records,
            },
            doctor,
            scheduler,
            governor,
            repositories,
            warnings,
        })
    }
}

/// The default size cap of [`serialize_bundle`]: 5 MiB.
pub const DEFAULT_BUNDLE_MAX_BYTES: usize = 5 * 1024 * 1024;

fn too_large() -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "maintenance.bundleTooLarge",
            "The diagnostics bundle is too large even without logs.",
        ),
    )
}

/// `bundle` as pretty JSON (two-space indent) of at most `max_bytes` UTF-8 bytes (TS default
/// [`DEFAULT_BUNDLE_MAX_BYTES`]): the oldest log records are dropped, a quarter at a time,
/// until it fits; `logs.included` stays truthful and `logs.available` unchanged.
///
/// # Errors
///
/// `InvalidArgument` (`maintenance.bundleTooLarge`) when even a bundle without logs is too
/// large.
pub fn serialize_bundle(bundle: &DiagnosticsBundle, max_bytes: usize) -> Result<String> {
    let mut start = 0;
    let records = &bundle.logs.records;
    loop {
        let kept = &records[start..];
        let candidate = DiagnosticsBundle {
            logs: BundleLogs {
                available: bundle.logs.available,
                included: kept.len(),
                records: kept.to_vec(),
            },
            ..bundle.clone()
        };
        let json = serde_json::to_string_pretty(&candidate).map_err(|_| too_large())?;
        if json.len() <= max_bytes {
            return Ok(json);
        }
        if kept.is_empty() {
            return Err(too_large());
        }
        start += kept.len().div_ceil(4);
    }
}
