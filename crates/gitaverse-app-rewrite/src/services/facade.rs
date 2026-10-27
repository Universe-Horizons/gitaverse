//! The base of the rewrite services: running commands through the pipeline (Template method;
//! port of `rewrite/services/facade.ts`).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{CommandExecutor, CommandResult, CommandSpec, RunOptions};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{AppError, Result};
use gitaverse_ports::FileSystemPort;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::ports::{RewritePorts, RewritePortsSource, rewrite_ports_of};

/// What every rewrite service needs (TS `RewriteServiceDeps`).
#[derive(Clone)]
pub struct RewriteServiceDeps {
    /// Runs the commands (its registry holds the handlers of `create_rewrite_handlers`).
    pub executor: Arc<CommandExecutor>,
    /// Where the rewrite ports come from for reads (default: the session's engine).
    pub ports: Option<RewritePortsSource>,
    /// Reads conflicted files (`ConflictService::parse`).
    pub fs: Option<Arc<dyn FileSystemPort>>,
}

impl RewriteServiceDeps {
    /// Dependencies with `executor` only.
    pub fn new(executor: Arc<CommandExecutor>) -> Self {
        Self {
            executor,
            ports: None,
            fs: None,
        }
    }
}

impl fmt::Debug for RewriteServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RewriteServiceDeps")
            .field("ports", &self.ports)
            .field("fs", &self.fs.is_some())
            .finish_non_exhaustive()
    }
}

/// Runs rewrite commands; each service converts its arguments into parameters (TS abstract
/// class `RewriteFacade`; the Rust services hold one).
#[derive(Clone)]
pub struct RewriteFacade {
    executor: Arc<CommandExecutor>,
    source: Option<RewritePortsSource>,
}

impl fmt::Debug for RewriteFacade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RewriteFacade")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

fn unexpected_result(command_type: &str) -> AppError {
    AppError::internal(format!(
        "the result of {command_type} does not have the shape of its rewrite handler"
    ))
}

impl RewriteFacade {
    /// A facade over `deps`.
    pub fn new(deps: &RewriteServiceDeps) -> Self {
        Self {
            executor: Arc::clone(&deps.executor),
            source: deps.ports.clone(),
        }
    }

    /// The executor commands run through.
    pub fn executor(&self) -> &Arc<CommandExecutor> {
        &self.executor
    }

    /// The rewrite ports of `session` (for reads that do not go through the pipeline).
    ///
    /// # Errors
    ///
    /// `Unsupported` (`rewrite.portsUnsupported`) when the source has none.
    pub fn ports(&self, session: &RepositorySession) -> Result<RewritePorts> {
        rewrite_ports_of(session, self.source.as_ref())
    }

    /// Runs the command `command_type` with `params` and reads its result as `R` (the result
    /// type of the rewrite handler registered for it).
    ///
    /// # Errors
    ///
    /// The executor's errors; `Internal` when the registered handler answers another shape.
    pub async fn command<P: Serialize + Sync, R: DeserializeOwned>(
        &self,
        session: &Arc<RepositorySession>,
        command_type: &str,
        params: &P,
        o: &RunOptions,
    ) -> Result<CommandResult<R>> {
        let params = serde_json::to_value(params).map_err(|_| unexpected_result(command_type))?;
        let spec = CommandSpec::new(command_type, params);
        let r = self.executor.run(session, &spec, o).await?;
        let value = serde_json::from_value(r.value).map_err(|_| unexpected_result(command_type))?;
        Ok(CommandResult {
            op_id: r.op_id,
            value,
            warnings: r.warnings,
            journal_entry_id: r.journal_entry_id,
        })
    }

    /// Runs after a conversion; conversion errors are returned without running anything (TS
    /// `commandWith`).
    ///
    /// # Errors
    ///
    /// The conversion's error, else as [`command`](Self::command).
    pub async fn command_with<T, P: Serialize + Sync, R: DeserializeOwned>(
        &self,
        converted: Result<T>,
        session: &Arc<RepositorySession>,
        command_type: &str,
        build: impl FnOnce(T) -> P,
        o: &RunOptions,
    ) -> Result<CommandResult<R>> {
        let value = converted?;
        self.command(session, command_type, &build(value), o).await
    }
}
