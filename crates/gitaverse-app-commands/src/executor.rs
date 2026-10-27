//! `CommandExecutor`: the fixed pipeline every mutation runs through (Template method;
//! architecture.md §8; port of `commands/executor.ts`).

use std::collections::HashMap;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_lite::FutureExt;
use gitaverse_app_session::{RefreshCause, RepoWriteOptions, RepositorySession};
use gitaverse_domain::{ChangeArea, RefName, RepoRelativePath};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, DetailValue, ErrorCode, EventBus, Message,
    Metrics, Result,
};
use gitaverse_ports::{ClockPort, FileSystemPort};
use serde_json::Value;
use tracing::Instrument;

use crate::handler::{CommandContext, ParamIssue, PreparedCommand, RefsTouched};
use crate::internal::engine::command_engine;
use crate::internal::state::{RefScope, read_state};
use crate::internal::step::{StepOutcome, StepRunner, StepSpec};
use crate::internal::support::{base36, command_error, internal_error, is_abort, panic_message};
use crate::journal::UndoJournal;
use crate::registry::CommandRegistry;
use crate::snapshot_store::{SnapshotRefs, SnapshotSpec, SnapshotStore};
use crate::types::{
    AllowDuringOperation, CancellationClass, CommandResult, CommandSpec, EntryStatus, JournalEntry,
    OpEvent, OpOutcome, OperationKind, OutputChunk, Progress, RecordedMessage, RunOptions, Warning,
};

/// Counter of finished operations (tags `type`, `result`).
pub const COMMANDS_FINISHED_METRIC: &str = "commands.finished";
/// Histogram of operation durations in milliseconds, lock wait included (tag `type`).
pub const COMMANDS_DURATION_METRIC: &str = "commands.duration_ms";

/// Collaborators of [`CommandExecutor`] (TS `CommandExecutorDeps`; the logger is `tracing`).
#[derive(Clone)]
pub struct CommandExecutorDeps {
    /// The handlers.
    pub registry: Arc<CommandRegistry>,
    /// The undo journal.
    pub journal: Arc<UndoJournal>,
    /// Snapshots.
    pub snapshots: Arc<SnapshotStore>,
    /// Operation ids and durations.
    pub clock: Arc<dyn ClockPort>,
    /// The finished counter and the duration histogram.
    pub metrics: Arc<dyn Metrics>,
    /// Checks for a stale `index.lock` (the session exposes no file system).
    pub fs: Arc<dyn FileSystemPort>,
}

impl fmt::Debug for CommandExecutorDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandExecutorDeps")
            .field("registry", &self.registry)
            .finish_non_exhaustive()
    }
}

struct ActiveOp {
    controller: CancellationToken,
    cancellable: CancellationClass,
    running: Arc<AtomicBool>,
}

/// What a body returns inside the lock.
struct Body<R> {
    value: R,
    warnings: Vec<Warning>,
    journal_entry_id: Option<String>,
    journal_changed: bool,
}

/// What an operation is, for events, the lock and metrics.
struct OpWhat<'a> {
    op_type: String,
    cancellable: CancellationClass,
    describe: Box<dyn FnOnce() -> Message + Send + 'a>,
    touches: Box<dyn FnOnce() -> Vec<ChangeArea> + Send + 'a>,
}

/// Areas whose change needs the index (and so a free `index.lock`).
const INDEX_AREAS: [ChangeArea; 3] = [ChangeArea::Index, ChangeArea::Worktree, ChangeArea::Head];

/// Emits `event`, logging (not propagating) a panicking listener: the pipeline must go on (the
/// executor is a panic boundary, rust-coding-standards.md §5.6).
fn emit_safely(events: &EventBus<OpEvent>, event: &OpEvent) {
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| events.emit(event)));
    if let Err(panic) = outcome {
        tracing::error!(
            event = event.name(),
            error = %panic_message(&*panic),
            "op event listener threw"
        );
    }
}

fn undo_unavailable(reason: ErrorCode) -> Warning {
    Warning::new(
        "undo.unavailable",
        RecordedMessage::new(
            "commands.undo.unavailable",
            "The command succeeded but could not be recorded for undo.",
        ),
    )
    .with_detail("reason", reason.as_str())
}

/// Runs commands: validate → `lock.write(touches)` → preconditions (operation in progress,
/// stale `index.lock`, the handler's own, e.g. published warnings) → snapshot → execute
/// (output and progress forwarded as events) → journal append (durable) → forced refresh +
/// fingerprint → `op.finished` / `journal.changed` → the lock's `WriteEnd`.
///
/// Every public method returns values: panics in handlers (and in op listeners) are converted
/// to `Internal` here (one of the panic boundaries, rust-coding-standards.md §5.6),
/// cancellation is `Err(Cancelled)`.
pub struct CommandExecutor {
    /// `op.*` and `journal.changed` events of every session this executor runs commands for.
    pub events: EventBus<OpEvent>,
    deps: CommandExecutorDeps,
    ops: Arc<Mutex<HashMap<String, ActiveOp>>>,
    seq: AtomicU64,
}

impl fmt::Debug for CommandExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandExecutor")
            .field("active", &self.active())
            .finish_non_exhaustive()
    }
}

impl CommandExecutor {
    /// An executor over `deps`.
    pub fn new(deps: CommandExecutorDeps) -> Self {
        Self {
            events: EventBus::new(),
            deps,
            ops: Arc::default(),
            seq: AtomicU64::new(0),
        }
    }

    fn ops(&self) -> MutexGuard<'_, HashMap<String, ActiveOp>> {
        self.ops.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The handlers this executor runs.
    pub fn registry(&self) -> &Arc<CommandRegistry> {
        &self.deps.registry
    }

    /// The snapshot store used for undo data.
    pub fn snapshots(&self) -> &Arc<SnapshotStore> {
        &self.deps.snapshots
    }

    /// The journal this executor appends to.
    pub fn journal(&self) -> &Arc<UndoJournal> {
        &self.deps.journal
    }

    /// Operation ids that are queued or running.
    pub fn active(&self) -> Vec<String> {
        self.ops().keys().cloned().collect()
    }

    /// Runs `spec` on `session`.
    ///
    /// Returns the handler's value (JSON) with warnings and the journal entry id.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (unknown type, invalid params with `details.issues`, a duplicate
    /// operation id; before locking and without events), `IndexLocked`, `OperationInProgress`
    /// or the handler's precondition error (nothing journaled, no snapshot), the handler's
    /// execution error, `Cancelled` when cancelled while queued (the handler never runs) or,
    /// for cooperative/kill handlers, while running; `Timeout` from `opts.call.timeout` while
    /// queued; `Internal` for defects.
    pub async fn run(
        &self,
        session: &Arc<RepositorySession>,
        spec: &CommandSpec,
        opts: &RunOptions,
    ) -> Result<CommandResult> {
        let Some(handler) = self.deps.registry.get(&spec.command_type) else {
            return Err(command_error(
                ErrorCode::InvalidArgument,
                "commands.unknownCommand",
                "Unknown command.",
            )
            .with_detail("type", spec.command_type.as_str()));
        };
        let cancellable = handler.cancellable();
        let allow = handler.allow_during_operation();
        let undoable = handler.undoable();
        let command_type = handler.command_type().to_owned();
        let prepared = std::panic::catch_unwind(AssertUnwindSafe(|| handler.prepare(&spec.params)));
        let prepared = match prepared {
            Err(panic) => {
                // A panicking validation is a defect of the handler.
                let message = panic_message(&*panic);
                tracing::error!(command = %spec.command_type, error = %message, "command schema threw");
                return Err(internal_error(&message));
            }
            Ok(Err(issues)) => {
                let issues: Vec<DetailValue> = issues.iter().map(ParamIssue::detail).collect();
                return Err(command_error(
                    ErrorCode::InvalidArgument,
                    "commands.invalidParams",
                    "The command parameters are invalid.",
                )
                .with_detail("type", spec.command_type.as_str())
                .with_detail("issues", DetailValue::List(issues)));
            }
            Ok(Ok(p)) => p,
        };
        let op_id = opts.op_id.clone().unwrap_or_else(|| self.new_op_id());
        let Some(registered) = self.register_op(&op_id, cancellable) else {
            return Err(command_error(
                ErrorCode::InvalidArgument,
                "commands.duplicateOpId",
                "An operation with this id is running.",
            )
            .with_detail("opId", op_id.as_str()));
        };
        let what = OpWhat {
            op_type: command_type.clone(),
            cancellable,
            describe: Box::new({
                let p = Arc::clone(&prepared);
                move || p.describe()
            }),
            touches: Box::new({
                let p = Arc::clone(&prepared);
                move || p.touches()
            }),
        };
        let pipeline_op_id = op_id.clone();
        self.operation(session, &op_id, registered, what, &opts.call, |ctx| {
            Box::pin(async move {
                self.pipeline(ctx, pipeline_op_id, command_type, undoable, allow, prepared)
                    .await
            })
        })
        .await
    }

    /// Cancels a queued or running operation. Queued operations are dropped (`Cancelled`,
    /// never executed); running `Cooperative`/`Kill` operations see their token cancelled;
    /// running `QueuedOnly` operations complete. Unknown ids are ignored.
    pub fn cancel(&self, op_id: &str) {
        let controller = {
            let ops = self.ops();
            let Some(op) = ops.get(op_id) else { return };
            if op.running.load(Ordering::SeqCst) && op.cancellable == CancellationClass::QueuedOnly
            {
                return;
            }
            op.controller.clone()
        };
        controller.cancel_with(AppError::cancelled());
    }

    fn new_op_id(&self) -> String {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let now = self.deps.clock.now().as_millis();
        format!("op-{}-{}", base36(now), base36(u128::from(seq)))
    }

    /// Registers `op_id` as queued; `None` when an operation with this id is active.
    fn register_op(
        &self,
        op_id: &str,
        cancellable: CancellationClass,
    ) -> Option<(CancellationToken, Arc<AtomicBool>)> {
        let mut ops = self.ops();
        if ops.contains_key(op_id) {
            return None;
        }
        let controller = CancellationToken::new();
        let running = Arc::new(AtomicBool::new(false));
        ops.insert(
            op_id.to_owned(),
            ActiveOp {
                controller: controller.clone(),
                cancellable,
                running: Arc::clone(&running),
            },
        );
        Some((controller, running))
    }

    /// Lock, events, metrics and defect conversion around `body`.
    async fn operation<'a, R, F>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        op_id: &'a str,
        (controller, running): (CancellationToken, Arc<AtomicBool>),
        what: OpWhat<'a>,
        call: &'a CallOptions,
        body: F,
    ) -> Result<CommandResult<R>>
    where
        R: Send + 'a,
        F: FnOnce(CommandContext) -> BoxFuture<'a, Result<Body<R>>> + Send + 'a,
    {
        let start = self.deps.clock.monotonic();
        let queue = CancellationToken::linked(&[&call.cancel, &controller]);
        let finished = Arc::new(AtomicBool::new(false));
        let op_type = what.op_type.clone();
        let repo_id = session.id.as_str().to_owned();
        let finish = |result: &Result<Body<R>>| {
            if finished.swap(true, Ordering::SeqCst) {
                return;
            }
            let outcome = match result {
                Ok(_) => OpOutcome::Ok,
                Err(e) if e.code() == ErrorCode::Cancelled => OpOutcome::Cancelled,
                Err(_) => OpOutcome::Error,
            };
            emit_safely(
                &self.events,
                &OpEvent::Finished {
                    op_id: op_id.to_owned(),
                    result: outcome,
                    error: result.as_ref().err().cloned(),
                    warnings: result
                        .as_ref()
                        .map(|b| b.warnings.clone())
                        .unwrap_or_default(),
                },
            );
            if result.as_ref().is_ok_and(|b| b.journal_changed) {
                emit_safely(
                    &self.events,
                    &OpEvent::JournalChanged {
                        repo_id: repo_id.clone(),
                    },
                );
            }
            let outcome_str = match outcome {
                OpOutcome::Ok => "ok",
                OpOutcome::Error => "error",
                OpOutcome::Cancelled => "cancelled",
            };
            self.deps
                .metrics
                .counter(
                    COMMANDS_FINISHED_METRIC,
                    &[("type", op_type.as_str()), ("result", outcome_str)],
                )
                .inc();
            let elapsed = self.deps.clock.monotonic().saturating_sub(start);
            self.deps
                .metrics
                .histogram(COMMANDS_DURATION_METRIC, &[("type", op_type.as_str())])
                .observe(elapsed.as_secs_f64() * 1000.0);
        };
        let span = tracing::debug_span!("command", op_id = %op_id, command = %what.op_type);
        let queued_only = what.cancellable == CancellationClass::QueuedOnly;
        let events = self.events.clone();
        let fut = async {
            let touches = (what.touches)();
            emit_safely(
                &self.events,
                &OpEvent::Started {
                    op_id: op_id.to_owned(),
                    repo_id: repo_id.clone(),
                    op_type: what.op_type.clone(),
                    description: (what.describe)(),
                },
            );
            let lock_opts = CallOptions {
                cancel: queue.token().clone(),
                timeout: call.timeout,
                priority: call.priority,
                ..CallOptions::default()
            };
            session
                .lock
                .write(
                    |lock_token| async {
                        running.store(true, Ordering::SeqCst);
                        let cancel = if queued_only {
                            CancellationToken::new()
                        } else {
                            lock_token
                        };
                        let out_events = events.clone();
                        let out_finished = Arc::clone(&finished);
                        let out_id = op_id.to_owned();
                        let progress_events = events.clone();
                        let progress_finished = Arc::clone(&finished);
                        let progress_id = op_id.to_owned();
                        let ctx = CommandContext::new(
                            Arc::clone(session),
                            command_engine(&session.engine),
                            cancel,
                            move |chunk: &OutputChunk| {
                                if !out_finished.load(Ordering::SeqCst) {
                                    emit_safely(
                                        &out_events,
                                        &OpEvent::Output {
                                            op_id: out_id.clone(),
                                            stream: chunk.stream,
                                            text: chunk.text.clone(),
                                        },
                                    );
                                }
                            },
                            move |progress: &Progress| {
                                if !progress_finished.load(Ordering::SeqCst) {
                                    emit_safely(
                                        &progress_events,
                                        &OpEvent::Progress {
                                            op_id: progress_id.clone(),
                                            progress: progress.clone(),
                                        },
                                    );
                                }
                            },
                        );
                        let r = body(ctx).await;
                        // Events go out inside the lock, before `WriteEnd` (architecture.md §8
                        // step 8).
                        finish(&r);
                        r
                    },
                    &RepoWriteOptions { touches },
                    &lock_opts,
                )
                .await
        };
        let result = match AssertUnwindSafe(fut.instrument(span.clone()))
            .catch_unwind()
            .await
        {
            Ok(r) => r,
            Err(panic) => {
                let message = panic_message(&*panic);
                let _enter = span.enter();
                tracing::error!(error = %message, "command failed with a defect");
                Err(internal_error(&message))
            }
        };
        drop(queue);
        self.ops().remove(op_id);
        finish(&result);
        match result {
            Err(e) => {
                if !is_abort(&e) {
                    let _enter = span.enter();
                    tracing::debug!(code = e.code().as_str(), "command failed");
                }
                Err(e)
            }
            Ok(body) => Ok(CommandResult {
                op_id: op_id.to_owned(),
                value: body.value,
                warnings: body.warnings,
                journal_entry_id: body.journal_entry_id,
            }),
        }
    }

    /// Steps 3–7 of the pipeline, inside the write lock.
    async fn pipeline(
        &self,
        ctx: CommandContext,
        op_id: String,
        command_type: String,
        undoable: bool,
        allow: AllowDuringOperation,
        prepared: Arc<dyn PreparedCommand>,
    ) -> Result<Body<Value>> {
        let session = Arc::clone(&ctx.session);
        let touches = prepared.touches();

        // 3. Preconditions: re-checked inside the lock (external git processes are outside it).
        self.builtin_preconditions(&ctx, &allow, &touches).await?;
        let mut warnings = prepared.preconditions(&ctx).await?;

        // 4. Snapshot.
        let mut snapshot = None;
        let mut scope = SnapshotRefs::Names(Vec::new());
        if undoable {
            scope = self.ref_scope(&ctx, prepared.refs_touched()).await?;
            ctx.progress(&Progress::phase("snapshot"));
            let snap = self
                .deps
                .snapshots
                .take(
                    &ctx,
                    &SnapshotSpec {
                        refs: scope.clone(),
                        index: touches.contains(&ChangeArea::Index),
                        backup_paths: prepared.discards_worktree(),
                        include_ignored: prepared.discards_ignored(),
                    },
                    &CallOptions::default(),
                )
                .await?;
            warnings.extend(snap.warnings.iter().cloned());
            snapshot = Some(snap);
        }
        if ctx.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }

        // 5. Execute.
        let value = match prepared.execute(&ctx).await {
            Ok(v) => v,
            Err(e) => {
                // A failed git write may still have changed the repository part-way (a checkout
                // or stash apply that stopped on a conflict, a hook that edited files, a bulk
                // operation): refresh the touched areas so read models do not stay stale until
                // the watcher catches up.
                refresh(&session, &touches).await;
                return Err(e);
            }
        };

        // 6. Journal (durable) before the refresh, so a refresh failure cannot lose the entry.
        let mut journal_entry_id = None;
        if let Some(snapshot) = &snapshot {
            let state_ctx = ctx.with_cancel(CancellationToken::new());
            let refs = match &scope {
                SnapshotRefs::All => RefScope::All,
                SnapshotRefs::Names(n) => {
                    RefScope::Names(n.iter().map(|r| r.as_str().to_owned()).collect())
                }
            };
            match read_state(&state_ctx, &refs, snapshot.index_captured).await {
                Err(e) => warnings.push(undo_unavailable(e.code())),
                Ok(after) => {
                    let entry = JournalEntry {
                        id: op_id.clone(),
                        at: u64::try_from(self.deps.clock.now().as_millis()).unwrap_or(u64::MAX),
                        entry_type: command_type,
                        params: prepared.params().clone(),
                        description: RecordedMessage::from(prepared.describe()),
                        touches: touches.clone(),
                        snapshot: Some(snapshot.id.clone()),
                        snapshot_commit: Some(snapshot.commit.as_str().to_owned()),
                        result: value.clone(),
                        after: Some(after),
                        status: EntryStatus::Done,
                    };
                    match self
                        .deps
                        .journal
                        .append(&session, &entry, &CallOptions::default())
                        .await
                    {
                        Ok(()) => journal_entry_id = Some(entry.id),
                        Err(e) => warnings.push(undo_unavailable(e.code())),
                    }
                }
            }
        }

        // 7. Forced refresh with fingerprint.
        refresh(&session, &touches).await;
        let journal_changed = journal_entry_id.is_some();
        Ok(Body {
            value,
            warnings,
            journal_entry_id,
            journal_changed,
        })
    }

    /// Stale `index.lock` (when the index may change) and operation in progress (unless
    /// allowed).
    async fn builtin_preconditions(
        &self,
        ctx: &CommandContext,
        allow: &AllowDuringOperation,
        touches: &[ChangeArea],
    ) -> Result<()> {
        let info = ctx.info();
        if info.worktree.is_some() && touches.iter().any(|a| INDEX_AREAS.contains(a)) {
            let rel = RepoRelativePath::parse("index.lock")?;
            let lock = info.git_dir.join(&rel);
            if self
                .deps
                .fs
                .exists(Path::new(lock.as_str()), &ctx.call_options())
                .await
            {
                return Err(command_error(
                    ErrorCode::IndexLocked,
                    "commands.indexLocked",
                    "Another git process holds the index lock. If none is running, remove index.lock.",
                )
                .with_path(lock.as_str()));
            }
        }
        let state = ctx
            .engine
            .discovery
            .operation_state(info, &ctx.call_options())
            .await?;
        if let Some(kind) = OperationKind::of(&state)
            && !allow.allows(kind)
        {
            return Err(command_error(
                ErrorCode::OperationInProgress,
                "commands.operationInProgress",
                "Another operation (merge, rebase, ...) is in progress.",
            )
            .with_detail("operation", kind.as_str()));
        }
        Ok(())
    }

    /// `Head` → the branch HEAD points at (none when detached); explicit names deduplicated.
    async fn ref_scope(&self, ctx: &CommandContext, touched: RefsTouched) -> Result<SnapshotRefs> {
        match touched {
            RefsTouched::All => Ok(SnapshotRefs::All),
            RefsTouched::Names(names) => {
                let mut out: Vec<RefName> = Vec::new();
                for n in names {
                    if !out.contains(&n) {
                        out.push(n);
                    }
                }
                Ok(SnapshotRefs::Names(out))
            }
            RefsTouched::Head => {
                let head = ctx
                    .engine
                    .discovery
                    .head(ctx.info(), &ctx.call_options())
                    .await?;
                Ok(SnapshotRefs::Names(head.ref_name.into_iter().collect()))
            }
        }
    }
}

/// Forced refresh of `touches` and a new fingerprint. The Rust scheduler never fails here (it
/// reports its own read failures as `refresh.failed`), so there is nothing to catch (TS converts
/// a rejected refresh into `refresh.failed`).
async fn refresh(session: &RepositorySession, touches: &[ChangeArea]) {
    session
        .refresh
        .force_refresh(touches, RefreshCause::Command)
        .await;
    session.refresh.record_fingerprint().await;
}

impl StepRunner for CommandExecutor {
    fn registry(&self) -> &CommandRegistry {
        &self.deps.registry
    }

    fn snapshots(&self) -> &SnapshotStore {
        &self.deps.snapshots
    }

    /// Runs an undo/redo step through the same lock, built-in preconditions (stale
    /// `index.lock`, no operation in progress), events and refresh as a command. Steps are
    /// `QueuedOnly`.
    fn run_step<'a, R: Send + 'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        step: StepSpec<'a, R>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<R>>> {
        Box::pin(async move {
            let op_id = self.new_op_id();
            let Some(registered) = self.register_op(&op_id, CancellationClass::QueuedOnly) else {
                return Err(AppError::internal("duplicate step operation id"));
            };
            let StepSpec {
                kind,
                description,
                touches,
                run,
            } = step;
            let body_touches = touches.clone();
            let what = OpWhat {
                op_type: kind.as_str().to_owned(),
                cancellable: CancellationClass::QueuedOnly,
                describe: Box::new(move || description),
                touches: Box::new(move || touches),
            };
            self.operation(session, &op_id, registered, what, opts, move |ctx| {
                Box::pin(async move {
                    self.builtin_preconditions(&ctx, &AllowDuringOperation::Never, &body_touches)
                        .await?;
                    let session = Arc::clone(&ctx.session);
                    let StepOutcome {
                        value,
                        warnings,
                        journal_changed,
                    } = run(ctx).await?;
                    refresh(&session, &body_touches).await;
                    Ok(Body {
                        value,
                        warnings,
                        journal_entry_id: None,
                        journal_changed,
                    })
                })
            })
            .await
        })
    }
}
