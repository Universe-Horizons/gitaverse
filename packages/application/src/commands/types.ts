/**
 * Records and contracts of the command pipeline: command kinds, handlers, contexts, results,
 * events, snapshots and journal entries (architecture.md §8, §13).
 */
import type { ZodType, ZodTypeDef } from 'zod';

import type { ChangeArea, HeadState, Oid, RefName, RepoPath } from '@git-averse/domain';
import type { AppError, AsyncResult, CallOptions, Logger, Message } from '@git-averse/kernel';
import type { Pathspec, ReadEngine, WriteEngine } from '@git-averse/ports';

import type { RepositorySession } from '../session/index.js';

/**
 * Every Round 1 command kind (the rows of the undo guarantees table, implementation-plan §5).
 * Handlers are written by the service modules (`local/`, `signing/`); later waves append kinds.
 */
export const commandKinds = [
  'stage',
  'unstage',
  'stageHunks',
  'unstageHunks',
  'applyPatch',
  'discard',
  'clean',
  'revertHunkFromCommit',
  'restoreFromCommit',
  'commit',
  'commit.amendMessage',
  'branch.create',
  'branch.delete',
  'branch.rename',
  'branch.checkout',
  'branch.setUpstream',
  'tag.create',
  'tag.delete',
  'tag.rename',
  'tag.move',
  'stash.push',
  'stash.apply',
  'stash.pop',
  'stash.drop',
  'stash.applyPaths',
  'stash.rename',
  'reset',
  'revert',
  'worktree.add',
  'worktree.remove',
  'worktree.lock',
  'worktree.unlock',
  'worktree.prune',
  'submodule.add',
  'submodule.init',
  'submodule.update',
  'submodule.remove',
  'ignore.add',
  'ignore.stopTracking',
  'hooks.setHooksPath',
  'hooks.setEnabled',
  'signing.configure',
] as const;

/** A command kind (`spec.type`). */
export type CommandKind = (typeof commandKinds)[number];

/**
 * Parameters per command kind. `unknown` here; handler modules narrow a kind by declaration
 * merging (`declare module '@git-averse/application' { interface CommandParams { commit: ... } }`),
 * which TypeScript allows because a narrower property type is assignable to the inherited one.
 */
// eslint-disable-next-line @typescript-eslint/no-empty-object-type -- augmentation target (see above)
export interface CommandParams extends Readonly<Record<CommandKind, unknown>> {}

/** Result value per command kind; narrowed by declaration merging like {@link CommandParams}. */
// eslint-disable-next-line @typescript-eslint/no-empty-object-type -- augmentation target (see above)
export interface CommandResults extends Readonly<Record<CommandKind, unknown>> {}

/** The result value of command kind `K`. */
export type ResultOf<K extends CommandKind> = CommandResults[K];

/** A request to run one command. */
export interface CommandSpec<K extends CommandKind = CommandKind> {
  readonly type: K;
  readonly params: CommandParams[K];
}

/** What a command does, for scheduling and policy. */
export type CommandCategory = 'local' | 'rewrite' | 'network' | 'maintenance';

/**
 * How a command reacts to cancellation:
 * - `queued-only`: cancellable while waiting for the write lock; once running it completes
 *   (local writes are short and must not be torn).
 * - `cooperative`: the handler receives an aborting `ctx.signal` and stops at a safe point.
 * - `kill`: like cooperative; engines kill the git process tree on abort (network commands).
 */
export type CancellationClass = 'queued-only' | 'cooperative' | 'kill';

/** The `kind` of an in-progress git operation (merge, rebase, ...). */
export type OperationKind = 'merge' | 'rebase' | 'cherryPick' | 'revert' | 'bisect';

/** A non-fatal note attached to a command result (published commits rewritten, no backup, ...). */
export interface Warning {
  /** Stable machine-readable code, `area.camelCase` (`undo.backupTooLarge`). */
  readonly code: string;
  readonly message: Message;
  readonly details?: Readonly<Record<string, string | number | boolean>>;
}

/** Progress of a running command. */
export interface Progress {
  /** Phase name (`snapshot`, `Receiving objects`, ...). */
  readonly phase: string;
  readonly done?: number;
  readonly total?: number;
  readonly message?: Message;
}

/** A chunk of command output (hook output, git progress text). */
export interface OutputChunk {
  readonly stream: 'stdout' | 'stderr';
  readonly text: string;
}

/** What a handler receives while it runs inside the write lock. */
export interface CommandContext {
  readonly session: RepositorySession;
  /** The session engine; ports it lacks answer `Err(Unsupported)`. */
  readonly engine: WriteEngine & ReadEngine;
  /** Aborts on cancellation for `cooperative`/`kill` handlers; never for `queued-only`. */
  readonly signal: AbortSignal;
  /** Forwarded as `op.output` events, in call order. */
  readonly output: (chunk: OutputChunk) => void;
  /** Forwarded as `op.progress` events. */
  readonly progress: (p: Progress) => void;
  readonly logger: Logger;
}

/**
 * One mutation (Command pattern). The executor calls, in this order and inside the write lock:
 * `preconditions`, then (when `undoable`) a snapshot, then `execute`.
 *
 * Methods use method syntax on purpose: a handler of one kind is stored in a registry of all
 * kinds, which needs parameter bivariance.
 */
export interface CommandHandler<K extends CommandKind = CommandKind, R = unknown> {
  readonly type: K;
  readonly kind: CommandCategory;
  readonly undoable: boolean;
  readonly cancellable: CancellationClass;
  /** Validates `spec.params` before the lock is taken (failures are `InvalidArgument`). */
  readonly schema: ZodType<CommandParams[K], ZodTypeDef, unknown>;
  /**
   * Additive: in-progress operations during which the command may run (`true`: any). Default:
   * none, so the executor returns `OperationInProgress` while a merge, rebase, ... is underway.
   */
  readonly allowDuringOperation?: boolean | readonly OperationKind[];
  describe(p: CommandParams[K]): Message;
  /** Areas refreshed after the command (and announced to the lock). */
  touches(p: CommandParams[K]): readonly ChangeArea[];
  /** Refs the snapshot captures: explicit names, the branch HEAD points at, or every ref. */
  refsTouched(p: CommandParams[K]): readonly RefName[] | 'head' | 'all';
  /** Paths whose uncommitted worktree data the command destroys (backed up when dirty). */
  discardsWorktree(p: CommandParams[K]): readonly Pathspec[] | false;
  /** Additive: the discard also removes ignored files (`clean -x`), so back them up too. */
  discardsIgnored?(p: CommandParams[K]): boolean;
  preconditions(ctx: CommandContext, p: CommandParams[K]): AsyncResult<readonly Warning[]>;
  execute(ctx: CommandContext, p: CommandParams[K]): AsyncResult<R>;
  /**
   * Custom undo; the default restores the snapshot (refs, HEAD, index, backup) with CAS. A
   * custom undo does its own compare-and-swap checks (`UndoConflict`, never forcing).
   */
  undo?(ctx: CommandContext, p: CommandParams[K], snap: RepoSnapshot, result: R): AsyncResult<void>;
  /** Custom redo; the default restores the recorded post-operation state with CAS. */
  redo?(ctx: CommandContext, p: CommandParams[K], snap: RepoSnapshot, result: R): AsyncResult<R>;
}

/** Palette/API description of a registered handler. */
export interface CommandDescriptor {
  readonly type: CommandKind;
  readonly kind: CommandCategory;
  readonly undoable: boolean;
  readonly cancellable: CancellationClass;
}

/** The outcome of a successful command. */
export interface CommandResult<R = unknown> {
  readonly opId: string;
  readonly value: R;
  readonly warnings: readonly Warning[];
  /** Set when the command was journaled (and can be undone). */
  readonly journalEntryId?: string;
}

/** Options of `CommandExecutor.run`. */
export interface RunOptions extends CallOptions {
  /** Operation id to use (e.g. the API request id), so `cancel(opId)` works before `op.started`. */
  readonly opId?: string;
}

/** Events of `CommandExecutor.events`. */
export interface OpEvents {
  'op.started': {
    readonly opId: string;
    readonly repoId: string;
    /** The command kind, or `undo` / `redo`. */
    readonly type: string;
    readonly description: Message;
  };
  'op.output': {
    readonly opId: string;
    readonly stream: 'stdout' | 'stderr';
    readonly text: string;
  };
  'op.progress': { readonly opId: string; readonly progress: Progress };
  'op.finished': {
    readonly opId: string;
    readonly result: 'ok' | 'error' | 'cancelled';
    readonly error?: AppError;
    readonly warnings: readonly Warning[];
  };
  'journal.changed': { readonly repoId: string };
}

/**
 * The state before a command (Memento), stored as a snapshot commit in the chain under
 * `refs/git-averse/undo`. Its tree holds `meta.json`, `refs` (the packed refs blob) and `index`
 * (the index tree); its parents are the previous snapshot, the HEAD commit and the backup commit.
 */
export interface RepoSnapshot {
  /** Stable id: the snapshot tree's object id (unchanged when the chain is rewritten by prune). */
  readonly id: string;
  readonly worktree: RepoPath;
  readonly head: HeadState;
  /** Blob of `<oid> <ref>` lines (and `- <ref>` for refs that did not exist). */
  readonly refs: Oid;
  /** `'all'`: the blob lists every ref; `'list'`: only the touched ones. Additive. */
  readonly refsMode: 'all' | 'list';
  /** `git write-tree` of the index; absent when not requested or not mergeable. */
  readonly indexTree?: Oid;
  /** Additive: whether the index was requested and captured (false when unmerged). */
  readonly indexCaptured: boolean;
  /** Backup commit of the dirty paths the command discards. */
  readonly backup?: Oid;
  /** Additive: repository-relative paths contained in `backup`. */
  readonly backupPaths: readonly string[];
  /** Milliseconds since the epoch (`ClockPort.now`). */
  readonly at: number;
  /** The snapshot commit in the undo chain. */
  readonly commit: Oid;
  /** Additive: notes produced while taking it (index not captured, backup skipped). */
  readonly warnings: readonly Warning[];
}

/** HEAD as recorded in the journal (plain JSON). */
export interface RecordedHead {
  readonly kind: 'branch' | 'detached' | 'unborn';
  readonly ref?: string;
  readonly oid?: string;
}

/** Repository state recorded in the journal after a command, for compare-and-swap undo. */
export interface RecordedState {
  readonly head: RecordedHead;
  /** Ref name to object id, `null` when the ref does not exist. */
  readonly refs: Readonly<Record<string, string | null>>;
  readonly indexTree?: string;
}

/** One journaled command of a worktree (persisted as a JSONL line). */
export interface JournalEntry {
  /** The operation id. */
  readonly id: string;
  readonly at: number;
  readonly type: string;
  readonly params: unknown;
  readonly description: Message;
  readonly touches: readonly ChangeArea[];
  /** Snapshot id (see {@link RepoSnapshot.id}); `null` when the command took none. */
  readonly snapshot: string | null;
  /** The snapshot commit when the entry was written (a hint: prune rewrites the chain). */
  readonly snapshotCommit?: string;
  readonly result: unknown;
  /** State after the command; `null` for entries migrated from schema 1 (not undoable). */
  readonly after: RecordedState | null;
  /** `done` entries can be undone (newest first); `undone` ones redone. */
  readonly status: 'done' | 'undone';
}
