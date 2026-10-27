//! The seam between the scenario DSL and the command pipeline (port of `commands.ts`).
//!
//! The DSL talks to a [`CommandRunner`]; a test binds one with `scenario().with_commands(...)`
//! or [`TestSessionOptions::commands`](crate::TestSessionOptions::commands). Without one every
//! command answers `Err(Unsupported)` ([`no_command_runner`]). Behind the `commands` feature,
//! `PipelineRunner` binds the real pipeline (`CommandExecutor` and `UndoJournal`).
//!
//! As in TypeScript, [`CommandSpec`] and [`CommandResult`] are structural: the type string with
//! JSON parameters, and the result as JSON (the pipeline's `CommandResult` serialised).

use std::sync::Arc;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A command request (TS `{ type, params }`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandSpec {
    /// The command type (`commit`, `branch.create`, ...).
    #[serde(rename = "type")]
    pub command_type: String,
    /// The parameters.
    pub params: Value,
}

impl CommandSpec {
    /// A request of `command_type` with `params`.
    pub fn new(command_type: impl Into<String>, params: Value) -> Self {
        Self {
            command_type: command_type.into(),
            params,
        }
    }
}

/// An opaque command outcome (TS `object`): the pipeline's result as JSON.
pub type CommandResult = Value;

/// Runs commands against one session (TS `CommandRunner`).
pub trait CommandRunner: Send + Sync {
    /// Runs `spec`.
    ///
    /// # Errors
    ///
    /// The pipeline's error; `Unsupported` without a pipeline.
    fn run<'a>(
        &'a self,
        spec: &'a CommandSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult>>;

    /// Undoes the newest journal entry.
    ///
    /// # Errors
    ///
    /// The journal's error; `Unsupported` without a pipeline.
    fn undo<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>>;

    /// Redoes the oldest undone journal entry.
    ///
    /// # Errors
    ///
    /// The journal's error; `Unsupported` without a pipeline.
    fn redo<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>>;
}

fn unsupported(what: &str) -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        Message::new(
            "testing.commands.notInstalled",
            format!("No command runner is installed in this test session ({what})."),
        ),
    )
}

/// The runner of a session without a command pipeline: every call is `Err(Unsupported)`.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCommandRunner;

impl CommandRunner for NoCommandRunner {
    fn run<'a>(
        &'a self,
        spec: &'a CommandSpec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult>> {
        let error = unsupported(&format!("run {}", spec.command_type));
        Box::pin(std::future::ready(Err(error)))
    }

    fn undo<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>> {
        Box::pin(std::future::ready(Err(unsupported("undo"))))
    }

    fn redo<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>> {
        Box::pin(std::future::ready(Err(unsupported("redo"))))
    }
}

/// The runner without a pipeline (TS `noCommandRunner`).
pub fn no_command_runner() -> Arc<dyn CommandRunner> {
    Arc::new(NoCommandRunner)
}

#[cfg(feature = "commands")]
pub use pipeline::PipelineRunner;

#[cfg(feature = "commands")]
mod pipeline {
    use std::sync::Arc;

    use gitaverse_app_commands::{CommandExecutor, RunOptions, UndoJournal};
    use gitaverse_app_session::RepositorySession;
    use gitaverse_kernel::{AppError, BoxFuture, CallOptions, Result};
    use serde::Serialize;

    use super::{CommandResult, CommandRunner, CommandSpec};

    /// The command pipeline bound to one session (what TS M-18 supplies to
    /// `scenario().withCommands(...)`): `executor.run`, `journal.undo` and `journal.redo`, the
    /// results serialised to JSON.
    pub struct PipelineRunner {
        /// The session the commands run on.
        pub session: Arc<RepositorySession>,
        /// The executor.
        pub executor: Arc<CommandExecutor>,
        /// The journal.
        pub journal: Arc<UndoJournal>,
    }

    impl std::fmt::Debug for PipelineRunner {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("PipelineRunner")
                .field("session", &self.session.id)
                .finish_non_exhaustive()
        }
    }

    fn to_json(value: &impl Serialize) -> Result<CommandResult> {
        serde_json::to_value(value)
            .map_err(|e| AppError::internal(format!("command result as JSON: {e}")))
    }

    impl CommandRunner for PipelineRunner {
        fn run<'a>(
            &'a self,
            spec: &'a CommandSpec,
            opts: &'a CallOptions,
        ) -> BoxFuture<'a, Result<CommandResult>> {
            Box::pin(async move {
                let spec = gitaverse_app_commands::CommandSpec::new(
                    &spec.command_type,
                    spec.params.clone(),
                );
                let run = RunOptions::from(opts.clone());
                let result = self.executor.run(&self.session, &spec, &run).await?;
                to_json(&result)
            })
        }

        fn undo<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>> {
            Box::pin(async move {
                let result = self
                    .journal
                    .undo(&self.session, &*self.executor, opts)
                    .await?;
                to_json(&result)
            })
        }

        fn redo<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<CommandResult>> {
            Box::pin(async move {
                let result = self
                    .journal
                    .redo(&self.session, &*self.executor, opts)
                    .await?;
                to_json(&result)
            })
        }
    }
}
