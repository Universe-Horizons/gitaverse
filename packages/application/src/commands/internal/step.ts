/**
 * The seam between `UndoJournal` and `CommandExecutor`: the journal runs undo and redo as
 * pipeline steps (lock, events, refresh) without importing the executor (no module cycles).
 */
import type { ChangeArea } from '@git-averse/domain';
import type { AsyncResult, CallOptions, Message } from '@git-averse/kernel';

import type { RepositorySession } from '../../session/index.js';
import type { CommandRegistry } from '../registry.js';
import type { SnapshotStore } from '../snapshot-store.js';
import type { CommandContext, CommandResult, Warning } from '../types.js';

/** An operation run inside the write lock with the executor's events and refresh. */
export interface StepSpec<R> {
  /** `op.started.type`. */
  readonly type: 'undo' | 'redo';
  readonly description: Message;
  /** Areas announced to the lock and force-refreshed afterwards. */
  readonly touches: readonly ChangeArea[];
  /**
   * The body. `journalChanged` reports whether it wrote to the journal (then `journal.changed`
   * is emitted).
   */
  run(ctx: CommandContext): AsyncResult<{
    readonly value: R;
    readonly warnings: readonly Warning[];
    readonly journalChanged: boolean;
  }>;
}

/** What the journal needs from the executor. `CommandExecutor` implements it. */
export interface StepRunner {
  readonly registry: CommandRegistry;
  readonly snapshots: SnapshotStore;
  runStep<R>(
    session: RepositorySession,
    step: StepSpec<R>,
    o?: CallOptions,
  ): AsyncResult<CommandResult<R>>;
}
