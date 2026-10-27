//! The handler contract (Command pattern) and the context a handler runs in (port of
//! `CommandHandler` and `CommandContext` of `commands/types.ts`).
//!
//! Handlers are typed ([`CommandHandler`], with associated parameter and output types) and
//! stored erased ([`AnyCommandHandler`]) in the registry, keyed by the TS command type string.
//! Parameters and results cross the erased boundary as `serde_json::Value`, which is also what
//! the journal stores, so a handler's types must survive a JSON round trip unchanged.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_session::RepositorySession;
use gitaverse_domain::{ChangeArea, RefName, RepositoryInfo};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, Result,
};
use gitaverse_ports::Pathspec;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::internal::engine::CommandEngine;
use crate::internal::support::command_error;
use crate::types::{
    AllowDuringOperation, CancellationClass, CommandCategory, CommandDescriptor, OutputChunk,
    Progress, RepoSnapshot, Warning,
};

type OutputSink = Arc<dyn Fn(&OutputChunk) + Send + Sync>;
type ProgressSink = Arc<dyn Fn(&Progress) + Send + Sync>;

/// What a handler receives while it runs inside the write lock (TS `CommandContext`).
///
/// Cloning shares the session, engine and sinks. The TS `logger` is the `tracing` facade: the
/// executor runs each operation inside a span with `op_id` and `command`.
#[derive(Clone)]
pub struct CommandContext {
    /// The session the command runs on.
    pub session: Arc<RepositorySession>,
    /// The session engine as a complete read and write engine; ports it lacks answer
    /// `Err(Unsupported)` (see [`command_engine`](crate::command_engine)).
    pub engine: CommandEngine,
    /// Cancelled on cancellation for `Cooperative`/`Kill` handlers; never for `QueuedOnly`
    /// (TS `signal`).
    pub cancel: CancellationToken,
    output: OutputSink,
    progress: ProgressSink,
}

impl fmt::Debug for CommandContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandContext")
            .field("session", &self.session.id)
            .field("cancelled", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl CommandContext {
    /// A context over `session` whose output and progress go to the given sinks.
    pub fn new(
        session: Arc<RepositorySession>,
        engine: CommandEngine,
        cancel: CancellationToken,
        output: impl Fn(&OutputChunk) + Send + Sync + 'static,
        progress: impl Fn(&Progress) + Send + Sync + 'static,
    ) -> Self {
        Self {
            session,
            engine,
            cancel,
            output: Arc::new(output),
            progress: Arc::new(progress),
        }
    }

    /// The repository (TS `ctx.session.info`).
    pub fn info(&self) -> &RepositoryInfo {
        &self.session.info
    }

    /// Call options carrying [`cancel`](Self::cancel) (TS `{ signal: ctx.signal }`).
    pub fn call_options(&self) -> CallOptions {
        CallOptions::with_cancel(self.cancel.clone())
    }

    /// Forwards `chunk` as an `op.output` event (in call order).
    pub fn output(&self, chunk: &OutputChunk) {
        (self.output)(chunk);
    }

    /// Forwards `progress` as an `op.progress` event.
    pub fn progress(&self, progress: &Progress) {
        (self.progress)(progress);
    }

    /// This context with `cancel` as its token.
    #[must_use]
    pub fn with_cancel(&self, cancel: CancellationToken) -> Self {
        Self {
            cancel,
            ..self.clone()
        }
    }
}

/// The refs a snapshot captures (TS `refsTouched(): readonly RefName[] | 'head' | 'all'`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefsTouched {
    /// Exactly these refs (missing ones are recorded as absent).
    Names(Vec<RefName>),
    /// The branch HEAD points at (none when detached).
    Head,
    /// Every ref.
    All,
}

/// One validation failure of command parameters (`details.issues` of the `InvalidArgument`
/// error): the dotted field path (empty for the whole value) and a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamIssue {
    /// Dotted path (`nested.n`).
    pub path: String,
    /// What is wrong.
    pub message: String,
}

impl ParamIssue {
    /// An issue at `path`.
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }

    pub(crate) fn detail(&self) -> DetailValue {
        DetailValue::Map(
            [
                ("path".to_owned(), DetailValue::from(self.path.as_str())),
                (
                    "message".to_owned(),
                    DetailValue::from(self.message.as_str()),
                ),
            ]
            .into_iter()
            .collect(),
        )
    }
}

fn unsupported_step(what: &'static str) -> AppError {
    command_error(
        ErrorCode::Unsupported,
        "commands.handler.noCustomStep",
        "The command has no custom undo or redo.",
    )
    .with_detail("step", what)
}

/// One mutation (Command pattern; TS `CommandHandler`). The executor calls, in this order and
/// inside the write lock: [`preconditions`](Self::preconditions), then (when
/// [`undoable`](Self::undoable)) a snapshot, then [`execute`](Self::execute).
///
/// Handlers never write undo state: they declare what undo needs (`undoable`, `touches`,
/// `refs_touched`, `discards_worktree`, `discards_ignored`) and the executor journals.
pub trait CommandHandler: Send + Sync + 'static {
    /// The validated parameters (TS `CommandParams[K]`).
    type Params: Serialize + DeserializeOwned + Send + Sync + 'static;
    /// The result value (TS `R`); must survive a JSON round trip (the journal replays it).
    type Output: Serialize + DeserializeOwned + Send + Sync + 'static;

    /// The command type (`branch.create`; TS `type`).
    fn command_type(&self) -> &str;
    /// What the command does (TS `kind`).
    fn category(&self) -> CommandCategory;
    /// Whether the command is snapshotted and journaled.
    fn undoable(&self) -> bool;
    /// How the command reacts to cancellation.
    fn cancellable(&self) -> CancellationClass;
    /// In-progress operations during which the command may run (default: none).
    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Never
    }

    /// Parses and validates the raw parameters before the lock is taken (the TS zod `schema`):
    /// by default `serde_json` deserialisation followed by [`validate`](Self::validate).
    /// Failures become `InvalidArgument` with the issues in `details.issues`.
    ///
    /// # Errors
    ///
    /// The validation issues.
    fn parse_params(&self, raw: &Value) -> std::result::Result<Self::Params, Vec<ParamIssue>> {
        let params: Self::Params = serde_json::from_value(raw.clone())
            .map_err(|e| vec![ParamIssue::new("", e.to_string())])?;
        let issues = self.validate(&params);
        if issues.is_empty() {
            Ok(params)
        } else {
            Err(issues)
        }
    }

    /// Checks beyond the structure (zod `.min(1)`, ranges, regexes, `.refine`); default none.
    fn validate(&self, _params: &Self::Params) -> Vec<ParamIssue> {
        Vec::new()
    }

    /// What the command does, for events and the journal.
    fn describe(&self, params: &Self::Params) -> Message;
    /// Areas refreshed after the command (and announced to the lock).
    fn touches(&self, params: &Self::Params) -> Vec<ChangeArea>;
    /// Refs the snapshot captures.
    fn refs_touched(&self, params: &Self::Params) -> RefsTouched;
    /// Paths whose uncommitted worktree data the command destroys (backed up when dirty);
    /// `None` for none (TS `false`).
    fn discards_worktree(&self, params: &Self::Params) -> Option<Vec<Pathspec>>;
    /// The discard also removes ignored files (`clean -x`), so back them up too (default no).
    fn discards_ignored(&self, _params: &Self::Params) -> bool {
        false
    }

    /// Checks run inside the lock before the snapshot; the warnings go to the result.
    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        params: &'a Self::Params,
    ) -> BoxFuture<'a, Result<Vec<Warning>>>;

    /// Performs the command.
    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        params: &'a Self::Params,
    ) -> BoxFuture<'a, Result<Self::Output>>;

    /// Whether [`undo`](Self::undo) is implemented (TS `undo` present). Return `true` when you
    /// override `undo`.
    fn has_undo(&self) -> bool {
        false
    }

    /// Custom undo; the default undo (when [`has_undo`](Self::has_undo) is false) restores the
    /// snapshot with compare-and-swap. A custom undo does its own compare-and-swap checks
    /// (`UndoConflict`, never forcing).
    fn undo<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _params: &'a Self::Params,
        _snapshot: &'a RepoSnapshot,
        _result: &'a Self::Output,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(std::future::ready(Err(unsupported_step("undo"))))
    }

    /// Whether [`redo`](Self::redo) is implemented (TS `redo` present).
    fn has_redo(&self) -> bool {
        false
    }

    /// Custom redo; the default restores the recorded post-command state with compare-and-swap
    /// (or re-executes commands that discard worktree data).
    fn redo<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _params: &'a Self::Params,
        _snapshot: &'a RepoSnapshot,
        _result: &'a Self::Output,
    ) -> BoxFuture<'a, Result<Self::Output>> {
        Box::pin(std::future::ready(Err(unsupported_step("redo"))))
    }
}

/// A handler stored erased in the registry: the static members and [`prepare`](Self::prepare),
/// which validates parameters into a [`PreparedCommand`].
pub trait AnyCommandHandler: Send + Sync {
    /// The command type.
    fn command_type(&self) -> &str;
    /// TS `kind`.
    fn category(&self) -> CommandCategory;
    /// Whether the command is journaled.
    fn undoable(&self) -> bool;
    /// Its cancellation class.
    fn cancellable(&self) -> CancellationClass;
    /// In-progress operations during which it may run.
    fn allow_during_operation(&self) -> AllowDuringOperation;
    /// Whether it has a custom undo.
    fn has_undo(&self) -> bool;
    /// Whether it has a custom redo.
    fn has_redo(&self) -> bool;
    /// Validates `raw` and binds the typed parameters to the handler.
    ///
    /// # Errors
    ///
    /// The validation issues.
    fn prepare(
        self: Arc<Self>,
        raw: &Value,
    ) -> std::result::Result<Arc<dyn PreparedCommand>, Vec<ParamIssue>>;

    /// The palette description.
    fn descriptor(&self) -> CommandDescriptor {
        CommandDescriptor {
            command_type: self.command_type().to_owned(),
            category: self.category(),
            undoable: self.undoable(),
            cancellable: self.cancellable(),
        }
    }
}

/// A handler with validated parameters: the erased per-call members of [`CommandHandler`].
pub trait PreparedCommand: Send + Sync {
    /// The validated parameters as JSON (what the journal stores).
    fn params(&self) -> &Value;
    /// See [`CommandHandler::describe`].
    fn describe(&self) -> Message;
    /// See [`CommandHandler::touches`].
    fn touches(&self) -> Vec<ChangeArea>;
    /// See [`CommandHandler::refs_touched`].
    fn refs_touched(&self) -> RefsTouched;
    /// See [`CommandHandler::discards_worktree`].
    fn discards_worktree(&self) -> Option<Vec<Pathspec>>;
    /// See [`CommandHandler::discards_ignored`].
    fn discards_ignored(&self) -> bool;
    /// See [`CommandHandler::preconditions`].
    fn preconditions<'a>(&'a self, ctx: &'a CommandContext) -> BoxFuture<'a, Result<Vec<Warning>>>;
    /// See [`CommandHandler::execute`]; the output as JSON.
    fn execute<'a>(&'a self, ctx: &'a CommandContext) -> BoxFuture<'a, Result<Value>>;
    /// See [`CommandHandler::undo`]; `result` is the journaled output.
    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        snapshot: &'a RepoSnapshot,
        result: &'a Value,
    ) -> BoxFuture<'a, Result<()>>;
    /// See [`CommandHandler::redo`]; `result` is the journaled output.
    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        snapshot: &'a RepoSnapshot,
        result: &'a Value,
    ) -> BoxFuture<'a, Result<Value>>;
}

struct Prepared<H: CommandHandler> {
    handler: Arc<H>,
    params: H::Params,
    json: Value,
}

fn not_json() -> AppError {
    command_error(
        ErrorCode::Internal,
        "commands.internal",
        "An unexpected error occurred while running the command.",
    )
    .with_cause_message("the command result is not representable as JSON")
}

fn invalid_result() -> AppError {
    command_error(
        ErrorCode::PreconditionFailed,
        "commands.journal.invalidResult",
        "The recorded command result is no longer valid.",
    )
}

impl<H: CommandHandler> PreparedCommand for Prepared<H> {
    fn params(&self) -> &Value {
        &self.json
    }

    fn describe(&self) -> Message {
        self.handler.describe(&self.params)
    }

    fn touches(&self) -> Vec<ChangeArea> {
        self.handler.touches(&self.params)
    }

    fn refs_touched(&self) -> RefsTouched {
        self.handler.refs_touched(&self.params)
    }

    fn discards_worktree(&self) -> Option<Vec<Pathspec>> {
        self.handler.discards_worktree(&self.params)
    }

    fn discards_ignored(&self) -> bool {
        self.handler.discards_ignored(&self.params)
    }

    fn preconditions<'a>(&'a self, ctx: &'a CommandContext) -> BoxFuture<'a, Result<Vec<Warning>>> {
        self.handler.preconditions(ctx, &self.params)
    }

    fn execute<'a>(&'a self, ctx: &'a CommandContext) -> BoxFuture<'a, Result<Value>> {
        Box::pin(async move {
            let out = self.handler.execute(ctx, &self.params).await?;
            serde_json::to_value(&out).map_err(|_| not_json())
        })
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        snapshot: &'a RepoSnapshot,
        result: &'a Value,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let result: H::Output =
                serde_json::from_value(result.clone()).map_err(|_| invalid_result())?;
            self.handler
                .undo(ctx, &self.params, snapshot, &result)
                .await
        })
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        snapshot: &'a RepoSnapshot,
        result: &'a Value,
    ) -> BoxFuture<'a, Result<Value>> {
        Box::pin(async move {
            let result: H::Output =
                serde_json::from_value(result.clone()).map_err(|_| invalid_result())?;
            let out = self
                .handler
                .redo(ctx, &self.params, snapshot, &result)
                .await?;
            serde_json::to_value(&out).map_err(|_| not_json())
        })
    }
}

impl<H: CommandHandler> AnyCommandHandler for H {
    fn command_type(&self) -> &str {
        CommandHandler::command_type(self)
    }

    fn category(&self) -> CommandCategory {
        CommandHandler::category(self)
    }

    fn undoable(&self) -> bool {
        CommandHandler::undoable(self)
    }

    fn cancellable(&self) -> CancellationClass {
        CommandHandler::cancellable(self)
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        CommandHandler::allow_during_operation(self)
    }

    fn has_undo(&self) -> bool {
        CommandHandler::has_undo(self)
    }

    fn has_redo(&self) -> bool {
        CommandHandler::has_redo(self)
    }

    fn prepare(
        self: Arc<Self>,
        raw: &Value,
    ) -> std::result::Result<Arc<dyn PreparedCommand>, Vec<ParamIssue>> {
        let params = self.parse_params(raw)?;
        let json = serde_json::to_value(&params).unwrap_or_else(|_| raw.clone());
        Ok(Arc::new(Prepared {
            handler: self,
            params,
            json,
        }))
    }
}
