/**
 * `RewriteUndoService`: undo with the rewrite extension (implementation-plan §5, "0.4 rewrite":
 * journal + `ORIG_HEAD` + abort-if-in-progress). While a merge, rebase, cherry-pick or revert is
 * in progress, undo first aborts it (git restores the state before it); when the newest journal
 * entry is the command that started that operation, the entry is then undone too (a no-op once
 * aborted, so it leaves the journal consistent). Otherwise undo is the journal's.
 */
import type { RepositoryOperationState } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import type {
  CommandExecutor,
  CommandResult,
  CommandSpec,
  JournalEntry,
  OperationKind,
  UndoJournal,
  Warning,
} from '../../commands/index.js';
import type { RepositorySession } from '../../session/index.js';
import { rewriteFail, warning } from '../internal/support.js';
import type { RewriteCommandKind } from '../types.js';

/** What the next undo does. */
export type RewriteUndoStep =
  /** Nothing to undo. */
  | { readonly kind: 'nothing' }
  /** Undo the newest journal entry. */
  | { readonly kind: 'undo'; readonly entry: JournalEntry }
  /** Abort the operation in progress (started outside this journal). */
  | { readonly kind: 'abort'; readonly operation: OperationKind }
  /** Abort the operation, then undo the entry that started it. */
  | {
      readonly kind: 'abortThenUndo';
      readonly operation: OperationKind;
      readonly entry: JournalEntry;
    }
  /** A bisect is in progress; it is ended with `git bisect reset`, not undone. */
  | { readonly kind: 'blocked'; readonly operation: 'bisect' };

/** Kinds whose stopped result leaves an operation in progress. */
const startingKinds: ReadonlySet<string> = new Set<RewriteCommandKind>([
  'merge',
  'rebase',
  'cherryPick',
]);

function stoppedOperation(entry: JournalEntry): string | undefined {
  const r: unknown = entry.result;
  if (typeof r !== 'object' || r === null) return undefined;
  const status: unknown = Reflect.get(r, 'status');
  const operation: unknown = Reflect.get(r, 'operation');
  return status === 'stopped' && typeof operation === 'string' ? operation : undefined;
}

/**
 * The next undo step for the operation `state` and the newest `done` journal entry (pure): see
 * the module comment.
 */
export function decideRewriteUndo(
  state: RepositoryOperationState,
  newest: JournalEntry | undefined,
): RewriteUndoStep {
  if (state.kind === 'bisect') return { kind: 'blocked', operation: 'bisect' };
  if (state.kind !== 'none') {
    if (
      newest !== undefined &&
      startingKinds.has(newest.type) &&
      stoppedOperation(newest) === state.kind
    ) {
      return { kind: 'abortThenUndo', operation: state.kind, entry: newest };
    }
    return { kind: 'abort', operation: state.kind };
  }
  return newest === undefined ? { kind: 'nothing' } : { kind: 'undo', entry: newest };
}

/** What an undo did. */
export interface RewriteUndoResult {
  /** The operation that was aborted first. */
  readonly aborted?: OperationKind;
  /** The journal entry undone. */
  readonly entry?: JournalEntry;
  readonly warnings: readonly Warning[];
}

/** Dependencies of {@link RewriteUndoService}. */
export interface RewriteUndoDeps {
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
}

/** Undo and redo including operations in progress. */
export class RewriteUndoService {
  readonly #executor: CommandExecutor;
  readonly #journal: UndoJournal;

  constructor(deps: RewriteUndoDeps) {
    this.#executor = deps.executor;
    this.#journal = deps.journal;
  }

  /** What {@link undo} would do now (for the "Undo …" label). */
  async next(session: RepositorySession, o?: CallOptions): AsyncResult<RewriteUndoStep> {
    const state = await session.engine.discovery.operationState(session.info, o);
    if (!state.ok) return state;
    const entries = await this.#journal.load(session, o);
    if (!entries.ok) return entries;
    const newest = [...entries.value].reverse().find((e) => e.status === 'done');
    return ok(decideRewriteUndo(state.value, newest));
  }

  /**
   * Undoes the newest step (see the module comment).
   *
   * @returns what was done; Err with `NotFound` when there is nothing to undo,
   * `PreconditionFailed` during a bisect, the abort's error, or the journal's undo error when
   * nothing was aborted (`UndoConflict`, `Stale`, ...). When the abort succeeded but undoing the
   * entry failed, the result carries a `rewrite.undoAfterAbort` warning.
   */
  async undo(session: RepositorySession, o?: CallOptions): AsyncResult<RewriteUndoResult> {
    const step = await this.next(session, o);
    if (!step.ok) return step;
    const s = step.value;
    switch (s.kind) {
      case 'nothing':
      case 'undo': {
        const r = await this.#journal.undo(session, this.#executor, o);
        return r.ok ? ok({ entry: r.value.value, warnings: r.value.warnings }) : r;
      }
      case 'blocked':
        return rewriteFail(
          'PreconditionFailed',
          'undo.bisect',
          'A bisect is in progress; end it before undoing.',
        );
      case 'abort':
      case 'abortThenUndo': {
        // `rewrite.abort` is registered by `createRewriteHandlers` but is not in the pipeline's
        // closed `CommandKind` union yet (see `rewrite/index.ts`).
        const spec = {
          type: 'rewrite.abort',
          params: { expect: s.operation },
        } as unknown as CommandSpec;
        const aborted = await this.#executor.run(session, spec, o);
        if (!aborted.ok) return aborted;
        if (s.kind === 'abort')
          return ok({ aborted: s.operation, warnings: aborted.value.warnings });
        const undone: Awaited<AsyncResult<CommandResult<JournalEntry>>> = await this.#journal.undo(
          session,
          this.#executor,
          o,
        );
        if (undone.ok) {
          return ok({
            aborted: s.operation,
            entry: undone.value.value,
            warnings: [...aborted.value.warnings, ...undone.value.warnings],
          });
        }
        return ok({
          aborted: s.operation,
          warnings: [
            ...aborted.value.warnings,
            warning(
              'rewrite.undoAfterAbort',
              'The operation was aborted, but its journal entry could not be undone.',
              { code: undone.error.code },
            ),
          ],
        });
      }
    }
  }

  /** Redoes the oldest undone entry (the journal's redo). */
  redo(session: RepositorySession, o?: CallOptions) {
    return this.#journal.redo(session, this.#executor, o);
  }
}
