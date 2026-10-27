//! `RewriteUndoService`: undo with the rewrite extension (implementation-plan §5, "0.4
//! rewrite": journal + `ORIG_HEAD` + abort-if-in-progress). While a merge, rebase, cherry-pick
//! or revert is in progress, undo first aborts it (git restores the state before it); when the
//! newest journal entry is the command that started that operation, the entry is then undone
//! too (a no-op once aborted, so it leaves the journal consistent). Otherwise undo is the
//! journal's. Port of `rewrite/services/undo.ts`.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{
    CommandExecutor, CommandResult, CommandSpec, EntryStatus, JournalEntry, OperationKind,
    RunOptions, UndoJournal, Warning,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::RepositoryOperationState;
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use serde::Serialize;
use serde_json::Value;

use crate::internal::support::{rewrite_error, warning};
use crate::types::SequencerParams;

/// What the next undo does (TS `RewriteUndoStep`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RewriteUndoStep {
    /// Nothing to undo.
    Nothing,
    /// Undo the newest journal entry.
    Undo {
        /// The entry.
        entry: JournalEntry,
    },
    /// Abort the operation in progress (started outside this journal).
    Abort {
        /// The operation.
        operation: OperationKind,
    },
    /// Abort the operation, then undo the entry that started it.
    AbortThenUndo {
        /// The operation.
        operation: OperationKind,
        /// The entry that started it.
        entry: JournalEntry,
    },
    /// A bisect is in progress; it is ended with `git bisect reset`, not undone.
    Blocked {
        /// Always [`OperationKind::Bisect`].
        operation: OperationKind,
    },
}

/// Kinds whose stopped result leaves an operation in progress.
const STARTING_KINDS: [&str; 3] = ["merge", "rebase", "cherryPick"];

fn stopped_operation(entry: &JournalEntry) -> Option<&str> {
    let Value::Object(r) = &entry.result else {
        return None;
    };
    match (r.get("status"), r.get("operation")) {
        (Some(Value::String(status)), Some(Value::String(op))) if status == "stopped" => {
            Some(op.as_str())
        }
        _ => None,
    }
}

/// The next undo step for the operation `state` and the newest `done` journal entry (pure;
/// see the module comment). TS `decideRewriteUndo`.
pub fn decide_rewrite_undo(
    state: &RepositoryOperationState,
    newest: Option<&JournalEntry>,
) -> RewriteUndoStep {
    match OperationKind::of(state) {
        Some(OperationKind::Bisect) => RewriteUndoStep::Blocked {
            operation: OperationKind::Bisect,
        },
        Some(kind) => match newest {
            Some(entry)
                if STARTING_KINDS.contains(&entry.entry_type.as_str())
                    && stopped_operation(entry) == Some(kind.as_str()) =>
            {
                RewriteUndoStep::AbortThenUndo {
                    operation: kind,
                    entry: entry.clone(),
                }
            }
            _ => RewriteUndoStep::Abort { operation: kind },
        },
        None => match newest {
            None => RewriteUndoStep::Nothing,
            Some(entry) => RewriteUndoStep::Undo {
                entry: entry.clone(),
            },
        },
    }
}

/// What an undo did (TS `RewriteUndoResult`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RewriteUndoResult {
    /// The operation that was aborted first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aborted: Option<OperationKind>,
    /// The journal entry undone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<JournalEntry>,
    /// Warnings of the abort and of the undo.
    pub warnings: Vec<Warning>,
}

/// Dependencies of [`RewriteUndoService`] (TS `RewriteUndoDeps`).
#[derive(Clone)]
pub struct RewriteUndoDeps {
    /// Runs the abort and the undo/redo steps.
    pub executor: Arc<CommandExecutor>,
    /// The journal.
    pub journal: Arc<UndoJournal>,
}

impl fmt::Debug for RewriteUndoDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RewriteUndoDeps").finish_non_exhaustive()
    }
}

/// Undo and redo including operations in progress.
#[derive(Clone)]
pub struct RewriteUndoService {
    executor: Arc<CommandExecutor>,
    journal: Arc<UndoJournal>,
}

impl fmt::Debug for RewriteUndoService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RewriteUndoService").finish_non_exhaustive()
    }
}

impl RewriteUndoService {
    /// A service over `deps`.
    pub fn new(deps: RewriteUndoDeps) -> Self {
        Self {
            executor: deps.executor,
            journal: deps.journal,
        }
    }

    /// What [`undo`](Self::undo) would do now (for the "Undo …" label).
    ///
    /// # Errors
    ///
    /// The engine's and the journal's read errors.
    pub async fn next(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
    ) -> Result<RewriteUndoStep> {
        let state = session
            .engine
            .discovery
            .operation_state(&session.info, o)
            .await?;
        let entries = self.journal.load(session, o).await?;
        let newest = entries.iter().rev().find(|e| e.status == EntryStatus::Done);
        Ok(decide_rewrite_undo(&state, newest))
    }

    /// Undoes the newest step (see the module comment). When the abort succeeded but undoing
    /// the entry failed, the result carries a `rewrite.undoAfterAbort` warning.
    ///
    /// # Errors
    ///
    /// `NotFound` when there is nothing to undo, `PreconditionFailed` during a bisect, the
    /// abort's error, or the journal's undo error when nothing was aborted (`UndoConflict`,
    /// `Stale`, ...).
    pub async fn undo(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
    ) -> Result<RewriteUndoResult> {
        match self.next(session, o).await? {
            RewriteUndoStep::Nothing | RewriteUndoStep::Undo { .. } => {
                let r = self.journal.undo(session, &*self.executor, o).await?;
                Ok(RewriteUndoResult {
                    aborted: None,
                    entry: Some(r.value),
                    warnings: r.warnings,
                })
            }
            RewriteUndoStep::Blocked { .. } => Err(rewrite_error(
                ErrorCode::PreconditionFailed,
                "rewrite.undo.bisect",
                "A bisect is in progress; end it before undoing.",
            )),
            RewriteUndoStep::Abort { operation } => {
                let aborted = self.abort(session, operation, o).await?;
                Ok(RewriteUndoResult {
                    aborted: Some(operation),
                    entry: None,
                    warnings: aborted,
                })
            }
            RewriteUndoStep::AbortThenUndo { operation, .. } => {
                let mut warnings = self.abort(session, operation, o).await?;
                match self.journal.undo(session, &*self.executor, o).await {
                    Ok(undone) => {
                        warnings.extend(undone.warnings);
                        Ok(RewriteUndoResult {
                            aborted: Some(operation),
                            entry: Some(undone.value),
                            warnings,
                        })
                    }
                    Err(e) => {
                        warnings.push(
                            warning(
                                "rewrite.undoAfterAbort",
                                "The operation was aborted, but its journal entry could not be undone.",
                            )
                            .with_detail("code", e.code().as_str()),
                        );
                        Ok(RewriteUndoResult {
                            aborted: Some(operation),
                            entry: None,
                            warnings,
                        })
                    }
                }
            }
        }
    }

    async fn abort(
        &self,
        session: &Arc<RepositorySession>,
        operation: OperationKind,
        o: &CallOptions,
    ) -> Result<Vec<Warning>> {
        let params = serde_json::to_value(SequencerParams {
            expect: Some(operation),
        })
        .unwrap_or(Value::Null);
        let spec = CommandSpec::new("rewrite.abort", params);
        let r = self
            .executor
            .run(session, &spec, &RunOptions::from(o.clone()))
            .await?;
        Ok(r.warnings)
    }

    /// Redoes the oldest undone entry (the journal's redo).
    ///
    /// # Errors
    ///
    /// The journal's redo errors.
    pub async fn redo(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
    ) -> Result<CommandResult<JournalEntry>> {
        self.journal.redo(session, &*self.executor, o).await
    }
}
