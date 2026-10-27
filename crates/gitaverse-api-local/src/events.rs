//! One marker type per event of the local group (TS `LocalEvents`):
//! `client.on::<OpFinished>(..)` (rust-coding-standards.md §14.2). Every event is scoped to
//! the repository of its operation: clients receive them after `repos.open`.

use crate::schemas::{
    JournalChangedPayload, OpFinishedPayload, OpOutputPayload, OpProgressPayload, OpStartedPayload,
};

gitaverse_api::api_event! {
    /// `op.started`: an operation was announced (before it queues on the lock).
    pub OpStarted = "op.started" (OpStartedPayload);
    /// `op.output`: a chunk of hook or git output (redacted, never merged).
    pub OpOutput = "op.output" (OpOutputPayload);
    /// `op.progress`: progress of a running operation.
    pub OpProgress = "op.progress" (OpProgressPayload);
    /// `op.finished`: an operation ended.
    pub OpFinished = "op.finished" (OpFinishedPayload);
    /// `journal.changed`: the undo journal of a repository changed.
    pub JournalChanged = "journal.changed" (JournalChangedPayload);
}
