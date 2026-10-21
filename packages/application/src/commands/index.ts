/**
 * Command pipeline (module M-18): handlers, registry, executor, snapshots, backups, the undo
 * journal and the undo guarantees (architecture.md §8, §13; features F-042, F-064, F-065).
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-18), kept minimal:
 *
 * 1. Names the sketch uses but nobody defines are defined here: `commandKinds`/`CommandKind`
 *    (the Round 1 rows of the guarantees table), `CommandParams` and `CommandResults` (default
 *    `unknown` per kind; handler modules narrow them by declaration merging), `ResultOf`,
 *    `Warning`, `Progress`, `OutputChunk`, `CommandDescriptor`, `CommandCategory`,
 *    `CancellationClass`, `OperationKind`, `RecordedState`/`RecordedHead`, `JournalEntry`,
 *    `UndoGuarantee`, `SnapshotSpec`, `BackupOptions`, `JournalKeep`, `RunOptions`.
 * 2. Additive members: `CommandHandler.allowDuringOperation` (commit concludes a merge, so the
 *    executor's operation-in-progress check is per handler) and `discardsIgnored` (back up
 *    ignored files too); `RepoSnapshot.refsMode`,
 *    `indexCaptured`, `backupPaths` and `warnings`; `CommandExecutor.runStep` (undo/redo run
 *    through the same lock, events and refresh), `registry`, `snapshots`, `active`;
 *    `SnapshotStore.list`/`refsOf` and a `hint` option on `read`; `UndoJournal.load`/`forget`;
 *    `UndoBackupStrategy.captureDetailed`; `RunOptions.opId` (so a caller can cancel before
 *    `op.started`).
 * 3. `CommandHandler.schema` is `ZodType<CommandParams[K], ZodTypeDef, unknown>`: the input
 *    side is `unknown` so schemas with defaults or transforms are accepted.
 * 4. A `FileSystemPort` is injected where the sketch has no way to reach the file system:
 *    `CommandExecutor` deps `fs` (stale `index.lock` check), `UndoJournal(store, clock, fs)`
 *    (repository identity) and `UndoBackupStrategy(fs)`. `SnapshotStore(clock, opts?)` takes
 *    the backup strategy and size cap in `opts`.
 * 5. `UndoBackupStrategy` does not use a temporary index: `WorkingTreePort.stage` cannot target
 *    another index file. Dirty files are read through `FileSystemPort` and stored with
 *    `hash-object -w` + `mktree` + `commit-tree` (same resulting commit; symbolic links are
 *    stored as their target's content, only the executable bit of modes is kept).
 * 6. `UndoJournal.undo/redo` take the executor as a `StepRunner` (the interface
 *    `CommandExecutor` implements), because the journal module must not import the executor
 *    (no module cycles, also through types). They return `CommandResult<JournalEntry>`.
 * 7. Journal schema 2 extends the schema-1 shape of `@git-averse/application-testing`'s
 *    `journalFixtures` with the post-command state (`after`) needed for compare-and-swap;
 *    schema-1 entries migrate with `after: null` and are not undoable (`PreconditionFailed`).
 *    `prune` writes a new segment (the store has no delete), switching segments through a
 *    versioned `head` document.
 * 8. Restoring a detached HEAD while HEAD is symbolic uses a detaching checkout (no port can
 *    `update-ref --no-deref HEAD`); worktree files are restored only from a backup, as the
 *    guarantees table says.
 */
export {
  commandKinds,
  type CancellationClass,
  type CommandCategory,
  type CommandContext,
  type CommandDescriptor,
  type CommandHandler,
  type CommandKind,
  type CommandParams,
  type CommandResult,
  type CommandResults,
  type CommandSpec,
  type JournalEntry,
  type OpEvents,
  type OperationKind,
  type OutputChunk,
  type Progress,
  type RecordedHead,
  type RecordedState,
  type RepoSnapshot,
  type ResultOf,
  type RunOptions,
  type Warning,
} from './types.js';
export { undoGuarantees, type UndoGuarantee } from './guarantees.js';
export { CommandRegistry } from './registry.js';
export {
  CommandExecutor,
  commandsDurationMetric,
  commandsFinishedMetric,
  type CommandExecutorDeps,
} from './executor.js';
export {
  SnapshotStore,
  undoRefName,
  type SnapshotSpec,
  type SnapshotStoreOptions,
} from './snapshot-store.js';
export { UndoBackupStrategy, type BackupOptions, type BackupOutcome } from './backup.js';
export { UndoJournal, type JournalKeep, type UndoJournalOptions } from './journal.js';
export { journalSchemaVersion as undoJournalSchemaVersion } from './journal-schema.js';
export type { StepRunner, StepSpec } from './internal/step.js';
