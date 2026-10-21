/**
 * `CommandExecutor`: the fixed pipeline every mutation runs through (Template method;
 * architecture.md §8).
 */
import {
  joinRepoPath,
  parseRepoRelativePath,
  type ChangeArea,
  type RefName,
} from '@git-averse/domain';
import {
  AppError,
  EventBus,
  err,
  invariant,
  linkSignals,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Message,
  type Metrics,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, FileSystemPort } from '@git-averse/ports';

import type { RepositorySession } from '../session/index.js';

import { neverAborts } from './internal/abort.js';
import { readState } from './internal/state.js';
import type { StepRunner, StepSpec } from './internal/step.js';
import { commandEngine, commandError, internalError, isAbort } from './internal/support.js';
import type { UndoJournal } from './journal.js';
import type { CommandRegistry } from './registry.js';
import type { SnapshotStore } from './snapshot-store.js';
import type {
  CancellationClass,
  CommandContext,
  CommandHandler,
  CommandKind,
  CommandResult,
  CommandSpec,
  JournalEntry,
  OpEvents,
  OperationKind,
  RepoSnapshot,
  ResultOf,
  RunOptions,
  Warning,
} from './types.js';

/** Collaborators of {@link CommandExecutor}. */
export interface CommandExecutorDeps {
  readonly registry: CommandRegistry;
  readonly journal: UndoJournal;
  readonly snapshots: SnapshotStore;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly metrics: Metrics;
  /** Additive: checks for a stale `index.lock` (the session exposes no file system). */
  readonly fs: FileSystemPort;
}

/** Counter of finished operations (tags `type`, `result`). */
export const commandsFinishedMetric = 'commands.finished';
/** Histogram of operation durations in milliseconds, lock wait included (tag `type`). */
export const commandsDurationMetric = 'commands.duration_ms';

interface ActiveOp {
  readonly controller: AbortController;
  readonly cancellable: CancellationClass;
  running: boolean;
}

interface Body<R> {
  readonly value: R;
  readonly warnings: readonly Warning[];
  readonly journalEntryId?: string;
  readonly journalChanged: boolean;
}

/** Areas whose change needs the index (and so a free `index.lock`). */
const indexAreas: ReadonlySet<ChangeArea> = new Set<ChangeArea>(['index', 'worktree', 'head']);

const indexLockParsed = parseRepoRelativePath('index.lock');
invariant(indexLockParsed.ok, 'index.lock is a valid relative path');
const indexLockRel = indexLockParsed.value;

function isOperationAllowed(
  allowed: CommandHandler['allowDuringOperation'],
  kind: OperationKind,
): boolean {
  if (allowed === true) return true;
  if (allowed === undefined || allowed === false) return false;
  return allowed.includes(kind);
}

/**
 * Runs commands: validate → `lock.write({ touches })` → preconditions (operation in progress,
 * stale `index.lock`, the handler's own, e.g. published warnings) → snapshot → execute (output
 * and progress forwarded as events) → journal append (durable) → forced refresh + fingerprint →
 * `op.finished` / `journal.changed` → the lock's `writeEnd`.
 *
 * Every public method returns values: defects thrown by handlers are converted to `Internal`
 * here (one of the two boundaries that may catch), cancellation is `Err(Cancelled)`.
 */
export class CommandExecutor implements StepRunner {
  /** `op.*` and `journal.changed` events of every session this executor runs commands for. */
  readonly events = new EventBus<OpEvents>();
  readonly #deps: CommandExecutorDeps;
  readonly #ops = new Map<string, ActiveOp>();
  #seq = 0;

  constructor(deps: CommandExecutorDeps) {
    this.#deps = deps;
  }

  /** The handlers this executor runs. */
  get registry(): CommandRegistry {
    return this.#deps.registry;
  }

  /** The snapshot store used for undo data. */
  get snapshots(): SnapshotStore {
    return this.#deps.snapshots;
  }

  /** Operation ids that are queued or running. */
  get active(): readonly string[] {
    return [...this.#ops.keys()];
  }

  /**
   * Runs `spec` on `session`.
   *
   * @returns the handler's value with warnings and the journal entry id; Err with
   * `InvalidArgument` (unknown kind or invalid params, before locking), `IndexLocked`,
   * `OperationInProgress` or the handler's precondition error (nothing journaled, no snapshot),
   * the handler's execution error, `Cancelled` when cancelled while queued (the handler never
   * runs) or, for cooperative/kill handlers, while running; `Internal` for defects.
   */
  async run<K extends CommandKind>(
    session: RepositorySession,
    spec: CommandSpec<K>,
    o?: RunOptions,
  ): AsyncResult<CommandResult<ResultOf<K>>> {
    const handler = this.#deps.registry.get(spec.type);
    if (handler === undefined) {
      return err(
        commandError('InvalidArgument', 'unknownCommand', 'Unknown command.', { type: spec.type }),
      );
    }
    let parsed: ReturnType<CommandHandler['schema']['safeParse']>;
    try {
      parsed = handler.schema.safeParse(spec.params);
    } catch (e: unknown) {
      // A throwing refinement is a defect of the handler's schema.
      this.#deps.logger.error('command schema threw', { type: spec.type, error: e });
      return err(internalError(e));
    }
    if (!parsed.success) {
      const issues = parsed.error.issues.map((i) => ({
        path: i.path.join('.'),
        message: i.message,
      }));
      return err(
        commandError('InvalidArgument', 'invalidParams', 'The command parameters are invalid.', {
          type: spec.type,
          issues,
        }),
      );
    }
    const params = parsed.data;
    const opId = o?.opId ?? this.#newOpId();
    if (this.#ops.has(opId)) {
      return err(
        commandError('InvalidArgument', 'duplicateOpId', 'An operation with this id is running.', {
          opId,
        }),
      );
    }
    const r = await this.#operation(
      session,
      opId,
      {
        type: spec.type,
        cancellable: handler.cancellable,
        describe: () => handler.describe(params),
        touches: () => handler.touches(params),
      },
      o,
      (ctx) => this.#pipeline(ctx, opId, handler, params),
    );
    return r;
  }

  /**
   * Cancels a queued or running operation. Queued operations are dropped (`Cancelled`, never
   * executed); running `cooperative`/`kill` operations see their signal abort; running
   * `queued-only` operations complete. Unknown ids are ignored.
   */
  cancel(opId: string): void {
    const op = this.#ops.get(opId);
    if (op === undefined) return;
    if (op.running && op.cancellable === 'queued-only') return;
    op.controller.abort(AppError.cancelled());
  }

  /**
   * Runs an undo/redo step through the same lock, built-in preconditions (stale `index.lock`, no
   * operation in progress), events and refresh as a command (used by `UndoJournal`). Steps are
   * `queued-only`.
   */
  async runStep<R>(
    session: RepositorySession,
    step: StepSpec<R>,
    o?: CallOptions,
  ): AsyncResult<CommandResult<R>> {
    return this.#operation(
      session,
      this.#newOpId(),
      {
        type: step.type,
        cancellable: 'queued-only',
        describe: () => step.description,
        touches: () => step.touches,
      },
      o,
      async (ctx) => {
        const builtin = await this.#builtinPreconditions(ctx, undefined, step.touches);
        if (!builtin.ok) return builtin;
        const r = await step.run(ctx);
        if (!r.ok) return r;
        await this.#refresh(ctx.session, step.touches);
        return ok(r.value);
      },
    );
  }

  #newOpId(): string {
    this.#seq++;
    return `op-${this.#deps.clock.now().toString(36)}-${this.#seq.toString(36)}`;
  }

  /** Lock, events, metrics and defect conversion around `body`. */
  async #operation<R>(
    session: RepositorySession,
    opId: string,
    what: {
      readonly type: string;
      readonly cancellable: CancellationClass;
      describe(): Message;
      touches(): readonly ChangeArea[];
    },
    o: CallOptions | undefined,
    body: (ctx: CommandContext) => AsyncResult<Body<R>>,
  ): AsyncResult<CommandResult<R>> {
    const start = this.#deps.clock.monotonic();
    const controller = new AbortController();
    const op: ActiveOp = { controller, cancellable: what.cancellable, running: false };
    this.#ops.set(opId, op);
    const queue = linkSignals(o?.signal, controller.signal);
    let finished = false;
    const logger = session.logger.child({ opId, command: what.type });
    const finish = (result: Result<Body<R>>): void => {
      if (finished) return;
      finished = true;
      const outcome = result.ok ? 'ok' : result.error.code === 'Cancelled' ? 'cancelled' : 'error';
      this.#emit('op.finished', {
        opId,
        result: outcome,
        ...(result.ok ? {} : { error: result.error }),
        warnings: result.ok ? result.value.warnings : [],
      });
      if (result.ok && result.value.journalChanged) {
        this.#emit('journal.changed', { repoId: session.id });
      }
      this.#deps.metrics
        .counter(commandsFinishedMetric, { type: what.type, result: outcome })
        .inc();
      this.#deps.metrics
        .histogram(commandsDurationMetric, { type: what.type })
        .observe(this.#deps.clock.monotonic() - start);
    };

    let result: Result<Body<R>>;
    try {
      const touches = what.touches();
      this.#emit('op.started', {
        opId,
        repoId: session.id,
        type: what.type,
        description: what.describe(),
      });
      result = await session.lock.write(
        async (lockSignal) => {
          op.running = true;
          const signal = what.cancellable === 'queued-only' ? neverAborts : lockSignal;
          const ctx: CommandContext = {
            session,
            engine: commandEngine(session.engine),
            signal,
            output: (chunk) => {
              if (!finished)
                this.#emit('op.output', { opId, stream: chunk.stream, text: chunk.text });
            },
            progress: (progress) => {
              if (!finished) this.#emit('op.progress', { opId, progress });
            },
            logger,
          };
          const r = await body(ctx);
          // Events go out inside the lock, before `writeEnd` (architecture.md §8 step 8).
          finish(r);
          return r;
        },
        {
          touches,
          signal: queue.signal,
          ...(o?.timeoutMs === undefined ? {} : { timeoutMs: o.timeoutMs }),
          ...(o?.priority === undefined ? {} : { priority: o.priority }),
        },
      );
    } catch (e: unknown) {
      logger.error('command failed with a defect', { error: e });
      result = err(internalError(e));
    } finally {
      queue.release();
      this.#ops.delete(opId);
    }
    finish(result);
    if (!result.ok) {
      if (!isAbort(result.error)) logger.debug('command failed', { code: result.error.code });
      return result;
    }
    return ok({
      opId,
      value: result.value.value,
      warnings: result.value.warnings,
      ...(result.value.journalEntryId === undefined
        ? {}
        : { journalEntryId: result.value.journalEntryId }),
    });
  }

  /** Steps 3–7 of the pipeline, inside the write lock. */
  async #pipeline(
    ctx: CommandContext,
    opId: string,
    handler: CommandHandler,
    params: unknown,
  ): AsyncResult<Body<unknown>> {
    const { session } = ctx;
    const touches = handler.touches(params);

    // 3. Preconditions: re-checked inside the lock (external git processes are outside it).
    const builtin = await this.#builtinPreconditions(ctx, handler.allowDuringOperation, touches);
    if (!builtin.ok) return builtin;
    const own = await handler.preconditions(ctx, params);
    if (!own.ok) return own;
    const warnings: Warning[] = [...own.value];

    // 4. Snapshot.
    let snapshot: RepoSnapshot | undefined;
    let scope: 'all' | readonly RefName[] = [];
    if (handler.undoable) {
      const resolved = await this.#refScope(ctx, handler.refsTouched(params));
      if (!resolved.ok) return resolved;
      scope = resolved.value;
      ctx.progress({ phase: 'snapshot' });
      const snap = await this.#deps.snapshots.take(ctx, {
        refs: scope,
        index: touches.includes('index'),
        backupPaths: handler.discardsWorktree(params),
        includeIgnored: handler.discardsIgnored?.(params) === true,
      });
      if (!snap.ok) return snap;
      snapshot = snap.value;
      warnings.push(...snap.value.warnings);
    }
    if (ctx.signal.aborted) return err(AppError.cancelled());

    // 5. Execute.
    const executed = await handler.execute(ctx, params);
    if (!executed.ok) {
      // A failed git write may still have changed the repository part-way (a checkout or stash
      // apply that stopped on a conflict, a hook that edited files, a bulk operation): refresh
      // the touched areas so read models do not stay stale until the watcher catches up.
      await this.#refresh(session, touches);
      return executed;
    }

    // 6. Journal (durable) before the refresh, so a refresh failure cannot lose the entry.
    let journalEntryId: string | undefined;
    if (snapshot !== undefined) {
      const after = await readState({ ...ctx, signal: neverAborts }, scope, snapshot.indexCaptured);
      if (!after.ok) {
        warnings.push(undoUnavailable(after.error.code));
      } else {
        const entry: JournalEntry = {
          id: opId,
          at: this.#deps.clock.now(),
          type: handler.type,
          params,
          description: handler.describe(params),
          touches: [...touches],
          snapshot: snapshot.id,
          snapshotCommit: snapshot.commit,
          result: executed.value,
          after: after.value,
          status: 'done',
        };
        const appended = await this.#deps.journal.append(session, entry);
        if (appended.ok) journalEntryId = entry.id;
        else warnings.push(undoUnavailable(appended.error.code));
      }
    }

    // 7. Forced refresh with fingerprint.
    await this.#refresh(session, touches);
    return ok({
      value: executed.value,
      warnings,
      ...(journalEntryId === undefined ? {} : { journalEntryId }),
      journalChanged: journalEntryId !== undefined,
    });
  }

  /** Stale `index.lock` (when the index may change) and operation in progress (unless allowed). */
  async #builtinPreconditions(
    ctx: CommandContext,
    allowDuringOperation: CommandHandler['allowDuringOperation'],
    touches: readonly ChangeArea[],
  ): AsyncResult<void> {
    const info = ctx.session.info;
    if (info.worktree !== null && touches.some((a) => indexAreas.has(a))) {
      const lock = joinRepoPath(info.gitDir, indexLockRel);
      if (await this.#deps.fs.exists(lock)) {
        return err(
          commandError(
            'IndexLocked',
            'indexLocked',
            'Another git process holds the index lock. If none is running, remove index.lock.',
            { path: lock },
          ),
        );
      }
    }
    const state = await ctx.engine.discovery.operationState(info, { signal: ctx.signal });
    if (!state.ok) return state;
    const kind = state.value.kind;
    if (kind !== 'none' && !isOperationAllowed(allowDuringOperation, kind)) {
      return err(
        commandError(
          'OperationInProgress',
          'operationInProgress',
          'Another operation (merge, rebase, ...) is in progress.',
          { operation: kind },
        ),
      );
    }
    return ok(undefined);
  }

  /** `'head'` → the branch HEAD points at (none when detached). */
  async #refScope(
    ctx: CommandContext,
    touched: readonly RefName[] | 'head' | 'all',
  ): AsyncResult<'all' | readonly RefName[]> {
    if (touched === 'all') return ok('all');
    if (touched !== 'head') return ok([...new Set(touched)]);
    const head = await ctx.engine.discovery.head(ctx.session.info, { signal: ctx.signal });
    if (!head.ok) return head;
    return ok(head.value.ref === undefined ? [] : [head.value.ref]);
  }

  async #refresh(session: RepositorySession, touches: readonly ChangeArea[]): Promise<void> {
    try {
      await session.refresh.forceRefresh(touches, 'command');
      await session.refresh.recordFingerprint();
    } catch (e: unknown) {
      const error =
        AppError.is(e) && e.code !== 'Internal'
          ? e
          : commandError(
              'Io',
              'refreshFailed',
              'The repository could not be refreshed.',
              undefined,
              e,
            );
      session.logger.warn('refresh after command failed', { code: error.code });
      try {
        session.events.emit('refresh.failed', { error });
      } catch (listenerError: unknown) {
        session.logger.error('refresh.failed listener threw', { error: listenerError });
      }
    }
  }

  #emit<K extends keyof OpEvents>(k: K, e: OpEvents[K]): void {
    try {
      this.events.emit(k, e);
    } catch (listenerError: unknown) {
      // A throwing listener is a defect of the listener; the pipeline must go on.
      this.#deps.logger.error('op event listener threw', { event: k, error: listenerError });
    }
  }
}

function undoUnavailable(reason: string): Warning {
  return {
    code: 'undo.unavailable',
    message: {
      key: 'commands.undo.unavailable',
      fallback: 'The command succeeded but could not be recorded for undo.',
    },
    details: { reason },
  };
}
