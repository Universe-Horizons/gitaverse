//! The seam between `UndoJournal` and `CommandExecutor`: the journal runs undo and redo as
//! pipeline steps (lock, events, refresh) without depending on the executor (port of
//! `commands/internal/step.ts`).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_session::RepositorySession;
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{BoxFuture, CallOptions, Message, Result};

use crate::handler::CommandContext;
use crate::registry::CommandRegistry;
use crate::snapshot_store::SnapshotStore;
use crate::types::{CommandResult, Warning};

/// The kind of a step (`op.started.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepKind {
    /// `undo`.
    Undo,
    /// `redo`.
    Redo,
}

impl StepKind {
    /// The TS string (`undo`, `redo`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }
}

/// What a step body returns. `journal_changed` reports whether it wrote to the journal (then
/// `journal.changed` is emitted).
#[derive(Debug, Clone, PartialEq)]
pub struct StepOutcome<R> {
    /// The step's value.
    pub value: R,
    /// Warnings for the result.
    pub warnings: Vec<Warning>,
    /// Whether the journal changed.
    pub journal_changed: bool,
}

/// The body of a step: runs inside the write lock with the executor's context.
pub type StepBody<'a, R> =
    Box<dyn FnOnce(CommandContext) -> BoxFuture<'a, Result<StepOutcome<R>>> + Send + 'a>;

/// An operation run inside the write lock with the executor's events and refresh (TS
/// `StepSpec`).
pub struct StepSpec<'a, R> {
    /// `op.started.type`.
    pub kind: StepKind,
    /// What the step does.
    pub description: Message,
    /// Areas announced to the lock and force-refreshed afterwards.
    pub touches: Vec<ChangeArea>,
    /// The body.
    pub run: StepBody<'a, R>,
}

impl<R> fmt::Debug for StepSpec<'_, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StepSpec")
            .field("kind", &self.kind)
            .field("touches", &self.touches)
            .finish_non_exhaustive()
    }
}

/// What the journal needs from the executor (TS `StepRunner`). `CommandExecutor` implements it.
pub trait StepRunner: Send + Sync {
    /// The handlers.
    fn registry(&self) -> &CommandRegistry;
    /// The snapshot store.
    fn snapshots(&self) -> &SnapshotStore;
    /// Runs `step` through the lock, the built-in preconditions, events and refresh.
    fn run_step<'a, R: Send + 'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        step: StepSpec<'a, R>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<R>>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_names_the_kind_and_touches_not_the_body() {
        let step: StepSpec<'_, ()> = StepSpec {
            kind: StepKind::Redo,
            description: Message::new("k", "Redo"),
            touches: vec![ChangeArea::Refs],
            run: Box::new(|_| {
                Box::pin(std::future::ready(Ok(StepOutcome {
                    value: (),
                    warnings: Vec::new(),
                    journal_changed: false,
                })))
            }),
        };
        assert_eq!(
            format!("{step:?}"),
            "StepSpec { kind: Redo, touches: [Refs], .. }"
        );
        assert_eq!(StepKind::Undo.as_str(), "undo");
        assert_eq!(StepKind::Redo.as_str(), "redo");
    }
}
