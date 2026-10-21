/**
 * What undo restores per command kind (implementation-plan §5): refs and HEAD always (with
 * compare-and-swap), the index when it was mergeable at snapshot time, and worktree files only
 * when they were captured in a backup.
 */
import { commandKinds, type CommandKind } from './types.js';

/** The guarantee of one command kind. */
export interface UndoGuarantee {
  readonly refs: true;
  readonly head: true;
  readonly index: 'ifMergeable';
  /** `backupOnly`: discarded worktree data comes back from the backup commit, nothing else. */
  readonly worktree: 'backupOnly' | 'none';
}

const none: UndoGuarantee = Object.freeze({
  refs: true,
  head: true,
  index: 'ifMergeable',
  worktree: 'none',
});
const backupOnly: UndoGuarantee = Object.freeze({
  refs: true,
  head: true,
  index: 'ifMergeable',
  worktree: 'backupOnly',
});

/** Kinds that discard worktree data and therefore back dirty paths up before running. */
const discarding: ReadonlySet<CommandKind> = new Set<CommandKind>([
  'discard',
  'clean',
  'revertHunkFromCommit',
  'restoreFromCommit',
  'branch.checkout',
  'stash.apply',
  'stash.pop',
  'stash.drop',
  'stash.applyPaths',
  'reset',
]);

const table: Partial<Record<CommandKind, UndoGuarantee>> = {};
for (const kind of commandKinds) table[kind] = discarding.has(kind) ? backupOnly : none;

/**
 * Undo guarantees per command kind. The model-based property test checks undo/redo sequences
 * against `observableState` using exactly these columns.
 */
export const undoGuarantees: Readonly<Record<CommandKind, UndoGuarantee>> = Object.freeze(
  // The loop above inserted a row for every element of `commandKinds`, so the record is complete.
  table as Record<CommandKind, UndoGuarantee>,
);
