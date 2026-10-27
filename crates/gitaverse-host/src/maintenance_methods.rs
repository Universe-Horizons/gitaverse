//! The maintenance method group (port of `maintenance-methods.ts`): M-49's `MaintenanceService`
//! and `DiagnosticsService` have no API group of their own, so the host serves them (F-070,
//! F-148):
//!
//! - `maintenance.capabilities { repoId }`: the tasks that can run and the commit-graph state;
//! - `maintenance.run { repoId, tasks, gc?, commitGraph? }`: the `maintenance.run` command
//!   (journaled, not undoable; `op.*` events of the local group; the correlation id is the
//!   operation id, so `commands.cancel` reaches it) answering the structured report;
//! - `diagnostics.export { minLevel?, includeLogs?, maxBytes? }`: the redacted diagnostics bundle
//!   as JSON text (oldest logs dropped until it fits `maxBytes`).

use std::sync::Arc;

use gitaverse_api::{Issues, LogLevelDto, MethodGroup, Validate, check};
use gitaverse_application::{
    DEFAULT_BUNDLE_MAX_BYTES, DiagnosticsBundle, DiagnosticsOptions, DiagnosticsService,
    MaintenanceCapabilities, MaintenanceCommitGraphOptions, MaintenanceGcOptions,
    MaintenanceReport, MaintenanceRunOptions, MaintenanceService, MaintenanceTask,
    RepositoryRegistry, RepositorySession, is_valid_prune, serialize_bundle,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, LogLevel, Message, Result};
use serde::{Deserialize, Serialize};

/// Method names of [`maintenance_methods`], in TS order (TS `maintenanceMethodNames`).
pub const MAINTENANCE_METHOD_NAMES: &[&str] = &[
    "maintenance.capabilities",
    "maintenance.run",
    "diagnostics.export",
];

/// Most tasks one request may name (TS `maintenanceTasks.length * 4`).
const MAX_TASKS: usize = 16;
/// Smallest `diagnostics.export` byte cap (64 KiB).
const MIN_BUNDLE_BYTES: u64 = 64 * 1024;
/// Largest `diagnostics.export` byte cap (64 MiB).
const MAX_BUNDLE_BYTES: u64 = 64 * 1024 * 1024;

/// Parameters of `maintenance.capabilities` (TS `z.object({ repoId }).strict()`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaintenanceCapabilitiesParams {
    /// The repository (1 to 256 characters; parsed by the handler).
    pub repo_id: String,
}

impl Validate for MaintenanceCapabilitiesParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::len_between(i, &self.repo_id, 1, 256));
    }
}

/// The commit-graph state of `maintenance.capabilities`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitGraphStateDto {
    /// A commit-graph file (or chain) exists.
    pub present: bool,
    /// It has changed-path Bloom filters.
    pub changed_paths: bool,
}

/// Result of `maintenance.capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceCapabilitiesResult {
    /// Tasks that would run here, in canonical order.
    pub supported: Vec<MaintenanceTask>,
    /// The commit-graph state (`null` without a maintenance port or in a shallow repository).
    pub commit_graph: Option<CommitGraphStateDto>,
}

/// Parameters of `maintenance.run` (TS `maintenanceParamsSchema.extend({ repoId }).strict()`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaintenanceRunMethodParams {
    /// The repository.
    pub repo_id: String,
    /// The tasks (1 to 16 entries).
    pub tasks: Vec<MaintenanceTask>,
    /// Options of `gc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gc: Option<MaintenanceGcOptions>,
    /// Options of the commit-graph write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_graph: Option<MaintenanceCommitGraphOptions>,
}

impl Validate for MaintenanceRunMethodParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("tasks", |i| {
            check::min_items(i, self.tasks.len(), 1);
            check::max_items(i, self.tasks.len(), MAX_TASKS);
        });
        if let Some(prune) = self.gc.as_ref().and_then(|g| g.prune.as_deref()) {
            issues.field("gc", |i| {
                i.field("prune", |i| {
                    check::refine(i, is_valid_prune(prune), "now, never or <n>.<unit>.ago");
                });
            });
        }
        issues.field("repoId", |i| check::len_between(i, &self.repo_id, 1, 256));
    }
}

/// Result of `maintenance.run`: the operation id and the report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceRunResult {
    /// The operation id (the request's correlation id).
    pub op_id: String,
    /// The structured report.
    pub report: MaintenanceReport,
}

/// Parameters of `diagnostics.export` (TS `.strict()`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticsExportParams {
    /// Lowest level included (default `debug`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_level: Option<LogLevelDto>,
    /// Leave the logs out with `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_logs: Option<bool>,
    /// Byte cap of the JSON text (64 KiB to 64 MiB; default 5 MiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

impl Validate for DiagnosticsExportParams {
    fn validate(&self, issues: &mut Issues) {
        if let Some(max) = self.max_bytes {
            issues.field("maxBytes", |i| {
                check::between(i, max, MIN_BUNDLE_BYTES, MAX_BUNDLE_BYTES);
            });
        }
    }
}

/// Result of `diagnostics.export`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsExportResult {
    /// The bundle as pretty-printed JSON.
    pub json: String,
    /// Its size in UTF-8 bytes.
    pub bytes: u64,
}

/// The method markers of the group (TS `MaintenanceMethods`).
pub mod methods {
    use super::{
        DiagnosticsExportParams, DiagnosticsExportResult, MaintenanceCapabilitiesParams,
        MaintenanceCapabilitiesResult, MaintenanceRunMethodParams, MaintenanceRunResult,
    };

    gitaverse_api::api_method! {
        /// `maintenance.capabilities`.
        pub MaintenanceCapabilities = "maintenance.capabilities" (MaintenanceCapabilitiesParams) -> MaintenanceCapabilitiesResult;
        /// `maintenance.run`.
        pub MaintenanceRun = "maintenance.run" (MaintenanceRunMethodParams) -> MaintenanceRunResult;
        /// `diagnostics.export`.
        pub DiagnosticsExport = "diagnostics.export" (DiagnosticsExportParams) -> DiagnosticsExportResult;
    }
}

/// Maintenance runs (TS `Pick<MaintenanceService, 'run' | 'capabilities'>`); implemented by
/// [`MaintenanceService`].
pub trait MaintenanceApi: Send + Sync {
    /// See [`MaintenanceService::run`].
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn run<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        tasks: &'a [MaintenanceTask],
        o: &'a MaintenanceRunOptions,
    ) -> BoxFuture<'a, Result<MaintenanceReport>>;

    /// See [`MaintenanceService::capabilities`].
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn capabilities<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MaintenanceCapabilities>>;
}

impl MaintenanceApi for MaintenanceService {
    fn run<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        tasks: &'a [MaintenanceTask],
        o: &'a MaintenanceRunOptions,
    ) -> BoxFuture<'a, Result<MaintenanceReport>> {
        Box::pin(MaintenanceService::run(self, session, tasks, o))
    }

    fn capabilities<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MaintenanceCapabilities>> {
        Box::pin(MaintenanceService::capabilities(self, session, o))
    }
}

/// The diagnostics export (TS `Pick<DiagnosticsService, 'export'>`); implemented by
/// [`DiagnosticsService`].
pub trait DiagnosticsApi: Send + Sync {
    /// See [`DiagnosticsService::export`].
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn export<'a>(&'a self, o: &'a DiagnosticsOptions) -> BoxFuture<'a, Result<DiagnosticsBundle>>;
}

impl DiagnosticsApi for DiagnosticsService {
    fn export<'a>(&'a self, o: &'a DiagnosticsOptions) -> BoxFuture<'a, Result<DiagnosticsBundle>> {
        Box::pin(DiagnosticsService::export(self, o))
    }
}

/// The open sessions (TS `Pick<RepositoryRegistry, 'get'>`); implemented by
/// [`RepositoryRegistry`].
pub trait MaintenanceSessions: Send + Sync {
    /// The open session with `id`.
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>>;
}

impl MaintenanceSessions for RepositoryRegistry {
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>> {
        RepositoryRegistry::get(self, id)
    }
}

/// Dependencies of [`maintenance_methods`] (TS `MaintenanceMethodsDeps`).
#[derive(Clone)]
pub struct MaintenanceMethodsDeps {
    /// Maintenance runs and capabilities.
    pub maintenance: Arc<dyn MaintenanceApi>,
    /// The diagnostics export.
    pub diagnostics: Arc<dyn DiagnosticsApi>,
    /// The open sessions.
    pub sessions: Arc<dyn MaintenanceSessions>,
}

impl std::fmt::Debug for MaintenanceMethodsDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaintenanceMethodsDeps")
            .finish_non_exhaustive()
    }
}

fn session_of(sessions: &dyn MaintenanceSessions, repo_id: &str) -> Result<Arc<RepositorySession>> {
    let id = RepoId::parse(repo_id)?;
    sessions.get(&id).ok_or_else(|| {
        AppError::new(
            ErrorCode::NotFound,
            Message::new(
                "error.api.repoNotOpen",
                "The repository {repoId} is not open.",
            )
            .with_param("repoId", repo_id.to_owned()),
        )
    })
}

const fn log_level_of(level: LogLevelDto) -> LogLevel {
    match level {
        LogLevelDto::Trace => LogLevel::Trace,
        LogLevelDto::Debug => LogLevel::Debug,
        LogLevelDto::Info => LogLevel::Info,
        LogLevelDto::Warn => LogLevel::Warn,
        LogLevelDto::Error => LogLevel::Error,
    }
}

/// The maintenance and diagnostics methods (TS `maintenanceMethods`).
pub fn maintenance_methods(deps: MaintenanceMethodsDeps) -> MethodGroup {
    let MaintenanceMethodsDeps {
        maintenance,
        diagnostics,
        sessions,
    } = deps;
    let caps = (Arc::clone(&maintenance), Arc::clone(&sessions));
    let run = (maintenance, sessions);
    MethodGroup::builder("maintenance")
        .method::<methods::MaintenanceCapabilities, _, _>(move |ctx, p| {
            let (maintenance, sessions) = (Arc::clone(&caps.0), Arc::clone(&caps.1));
            async move {
                let session = session_of(&*sessions, &p.repo_id)?;
                let r = maintenance.capabilities(&session, ctx.options()).await?;
                Ok(MaintenanceCapabilitiesResult {
                    supported: r.supported,
                    commit_graph: r.commit_graph.map(|c| CommitGraphStateDto {
                        present: c.present,
                        changed_paths: c.changed_paths,
                    }),
                })
            }
        })
        .method::<methods::MaintenanceRun, _, _>(move |ctx, p| {
            let (maintenance, sessions) = (Arc::clone(&run.0), Arc::clone(&run.1));
            async move {
                let session = session_of(&*sessions, &p.repo_id)?;
                let op_id = ctx.correlation_id().to_owned();
                // Only the options the client sent (TS exact optional properties).
                let o = MaintenanceRunOptions {
                    op_id: Some(op_id.clone()),
                    call: ctx.options().clone(),
                    gc: p.gc,
                    commit_graph: p.commit_graph,
                };
                let report = maintenance.run(&session, &p.tasks, &o).await?;
                Ok(MaintenanceRunResult { op_id, report })
            }
        })
        .method::<methods::DiagnosticsExport, _, _>(move |ctx, p| {
            let diagnostics = Arc::clone(&diagnostics);
            async move {
                let o = DiagnosticsOptions {
                    min_level: p.min_level.map(log_level_of),
                    max_log_records: None,
                    include_logs: p.include_logs,
                    call: ctx.options().clone(),
                };
                let bundle = diagnostics.export(&o).await?;
                let max = p.max_bytes.map_or(DEFAULT_BUNDLE_MAX_BYTES, |m| {
                    usize::try_from(m).unwrap_or(usize::MAX)
                });
                let json = serialize_bundle(&bundle, max)?;
                let bytes = u64::try_from(json.len()).unwrap_or(u64::MAX);
                Ok(DiagnosticsExportResult { json, bytes })
            }
        })
        .build()
}
