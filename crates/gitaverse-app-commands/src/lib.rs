//! Gitaverse application layer (L3), command pipeline: handlers, registry, executor, snapshots,
//! backups, the undo journal and the undo guarantees (architecture.md §8, §13; features F-042,
//! F-064, F-065).
//!
//! Port of `packages/application/src/commands` (TS module M-18). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crate `gitaverse-app-session` (the TS imports of
//! `../session/index.js`), and only on its public items.
//!
//! This crate does no I/O: files, documents, time and git come from the ports (`clippy.toml`
//! bans the `std` I/O APIs).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `commandKinds`, `CommandKind` | [`COMMAND_KINDS`] (the set of types is open: strings) |
//! | `CommandParams`, `CommandResults`, `ResultOf` (declaration merging) | the associated types of [`CommandHandler`]; parameters and results cross the registry as `serde_json::Value` |
//! | `CommandHandler` | [`CommandHandler`] (typed) stored as [`AnyCommandHandler`] (erased), validated into a [`PreparedCommand`] |
//! | `CommandHandler.schema` (zod) | [`CommandHandler::parse_params`] (serde) + [`CommandHandler::validate`] |
//! | `refsTouched(): RefName[] \| 'head' \| 'all'` | [`RefsTouched`] |
//! | `discardsWorktree(): Pathspec[] \| false` | `Option<Vec<Pathspec>>` |
//! | `allowDuringOperation?: boolean \| OperationKind[]` | [`AllowDuringOperation`] |
//! | `CommandContext` (`signal`, `output`, `progress`, `logger`) | [`CommandContext`] (`cancel`, `output()`, `progress()`; logging is `tracing`) |
//! | `ReadEngine & WriteEngine`, `commandEngine` | [`CommandEngine`], [`command_engine`] |
//! | `OpEvents` | [`OpEvent`] (variants named after the TS events, `name()`) |
//! | `Message` stored in journals and snapshots | [`RecordedMessage`] (kernel messages have static keys) |
//! | `undoGuarantees` (a frozen record) | [`undo_guarantees`], [`undo_guarantee`] (every registered kind, not only `commandKinds`; [`undo_guarantee_gaps`] checks a registry against them) |
//! | `undoRefName`, `commandsFinishedMetric`, `commandsDurationMetric`, `undoJournalSchemaVersion` | [`UNDO_REF_NAME`], [`COMMANDS_FINISHED_METRIC`], [`COMMANDS_DURATION_METRIC`], [`UNDO_JOURNAL_SCHEMA_VERSION`] |
//! | `StepRunner`, `StepSpec` | [`StepRunner`], [`StepSpec`] (+ [`StepKind`], [`StepOutcome`], [`StepBody`]) |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! # Items other crates need beyond the TS barrel
//!
//! - [`command_engine`]: TS `commands/internal/support.ts` `commandEngine` (the read and write
//!   engine of a command context). Outside the TS barrel; needed by
//!   `gitaverse-application-testing` (feature `commands`, port of
//!   `commands/__fixtures__/harness.ts`).
//! - [`undo_support`]: the compare-and-swap helpers of the default undo (TS
//!   `commands/internal/state.ts`), the refs blob codec, the repository identity helpers and the
//!   journal schema (TS `journal-schema.ts`). Outside the TS barrel; needed by
//!   `gitaverse-app-rewrite` (its undo tests read journal lines and the repository identity:
//!   `JournalLine`, `read_identity`, `worktree_key`, TS deep imports of `commands/internal`) and
//!   by this crate's own integration tests (`tests/internal.rs`, `tests/journal.rs`), which must
//!   live in `tests/` because they use `gitaverse-application-testing` (rust-coding-standards.md
//!   §13.1). It is a module rather than root items so that its generic names (`transition`,
//!   `read_refs`, `JournalLine`, ...) stay out of the facade root (listed in
//!   rust-coding-standards.md §13.1).
//!
//! [`RefsMode`] and [`RefsContent`] are root items because barrel types use them:
//! `RepoSnapshot::refs_mode` (TS `refsMode: 'all' | 'list'`) and the result of
//! `SnapshotStore::refs_of` (TS `RefsContent`).
//!
//! The test fixtures that the tests of local, remote and signing import from this module
//! (`__fixtures__/fake-git.ts`, `__fixtures__/harness.ts`, `__fixtures__/sample-handlers.ts`,
//! `__fixtures__/file-store.ts`) are ported into `gitaverse_application_testing::commands`
//! (feature `commands`).

mod backup;
mod executor;
mod guarantees;
mod handler;
mod internal;
mod journal;
mod journal_schema;
mod registry;
mod snapshot_store;
mod types;

pub use backup::{BackupOptions, BackupOutcome, UndoBackupStrategy};
pub use executor::{
    COMMANDS_DURATION_METRIC, COMMANDS_FINISHED_METRIC, CommandExecutor, CommandExecutorDeps,
};
pub use guarantees::{
    IndexGuarantee, UndoGuarantee, WorktreeGuarantee, undo_guarantee, undo_guarantee_gaps,
    undo_guarantees,
};
pub use handler::{
    AnyCommandHandler, CommandContext, CommandHandler, ParamIssue, PreparedCommand, RefsTouched,
};
pub use internal::engine::{CommandEngine, command_engine};
pub use internal::refs_blob::{RefsContent, RefsMode};
pub use internal::step::{StepBody, StepKind, StepOutcome, StepRunner, StepSpec};
pub use journal::{JournalKeep, UndoJournal};
pub use journal_schema::JOURNAL_SCHEMA_VERSION as UNDO_JOURNAL_SCHEMA_VERSION;
pub use registry::CommandRegistry;
pub use snapshot_store::{
    SnapshotKeep, SnapshotRefs, SnapshotSpec, SnapshotStore, SnapshotStoreOptions, UNDO_REF_NAME,
};
pub use types::{
    AllowDuringOperation, COMMAND_KINDS, CancellationClass, CommandCategory, CommandDescriptor,
    CommandResult, CommandSpec, EntryStatus, JournalEntry, OpEvent, OpOutcome, OperationKind,
    OutputChunk, OutputStream, Progress, RecordedHead, RecordedMessage, RecordedState,
    RepoSnapshot, RunOptions, Warning, WarningDetail,
};

/// Helpers outside the TS barrel (TS `commands/internal/*` and `journal-schema.ts`): the
/// compare-and-swap state helpers of the default undo, the refs blob codec, the repository
/// identity of journals, the stable path hash and the journal line schema.
pub mod undo_support {
    pub use crate::internal::identity::{
        derived_identity, normalize_for_identity, read_identity, worktree_key,
    };
    pub use crate::internal::refs_blob::{decode_refs, encode_refs};
    pub use crate::internal::state::{
        RefScope, TransitionOptions, read_head, read_index_tree, read_refs, read_state, transition,
        verify_at,
    };
    pub use crate::internal::support::stable_hash;
    pub use crate::journal_schema::{
        DropReason, DroppedLine, EntryLine, JOURNAL_MIGRATIONS, JOURNAL_SCHEMA_VERSION,
        JournalHeader, JournalLine, JournalMigration, ParsedJournal, ReplayedJournal,
        journal_migration, parse_journal, replay_journal,
    };
}
