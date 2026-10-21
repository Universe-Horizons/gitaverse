/** `MaintenanceService` (F-070): runs maintenance tasks through the command pipeline. */
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import { engineHas, type ClockPort, type FileSystemPort } from '@git-averse/ports';

import type {
  CommandExecutor,
  CommandHandler,
  CommandSpec,
  RunOptions,
} from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import { maintenanceRunHandler } from './handler.js';
import type { MaintenanceExtrasPort } from './ports.js';
import { normalizeTasks } from './tasks.js';
import {
  maintenanceCommandKind,
  type MaintenanceOptions,
  type MaintenanceReport,
  type MaintenanceRunParams,
  type MaintenanceTask,
} from './types.js';

/** Options of `MaintenanceService.run`. */
export type MaintenanceRunOptions = RunOptions & MaintenanceOptions;

/** What the service tells about one repository without running anything. */
export interface MaintenanceCapabilities {
  /** Tasks that would actually run here (others are reported `skipped`). */
  readonly supported: readonly MaintenanceTask[];
  readonly commitGraph: { readonly present: boolean; readonly changedPaths: boolean } | null;
}

/** Runs maintenance as `maintenance`-kind commands (write lock, background priority). */
export class MaintenanceService {
  readonly #executor: Pick<CommandExecutor, 'run'>;
  readonly #extras: MaintenanceExtrasPort | undefined;

  constructor(deps: {
    readonly executor: Pick<CommandExecutor, 'run'>;
    readonly extras?: MaintenanceExtrasPort | undefined;
  }) {
    this.#executor = deps.executor;
    this.#extras = deps.extras;
  }

  /**
   * Runs `tasks` (deduplicated, in canonical order) and reports each. One task failing does not
   * stop the others; cancellation yields `status: 'cancelled'` with the remaining tasks skipped.
   *
   * @returns the report; Err `InvalidArgument` (no/unknown task, bad option), `Cancelled`
   *   (before it started), `OperationInProgress` (merge/rebase underway), lock errors.
   */
  async run(
    session: RepositorySession,
    tasks: readonly MaintenanceTask[],
    o: MaintenanceRunOptions = {},
  ): AsyncResult<MaintenanceReport> {
    const normalized = normalizeTasks(tasks);
    if (!normalized.ok) return normalized;
    const { gc, commitGraph, ...runOptions } = o;
    const params: MaintenanceRunParams = {
      tasks: normalized.value,
      ...(gc === undefined ? {} : { gc }),
      ...(commitGraph === undefined ? {} : { commitGraph }),
    };
    // Outside the pipeline's closed `CommandKind` union, like the remote kinds (index.ts).
    // The kind string is what the registry keys on; the spec type is only the closed union.
    const spec = { type: maintenanceCommandKind, params } as unknown as CommandSpec;
    const r = await this.#executor.run(session, spec, runOptions);
    // The value was produced by the handler registered for `maintenance.run`.
    return r.ok ? ok(r.value.value as MaintenanceReport) : r;
  }

  /** `gc` only. */
  gc(session: RepositorySession, o?: MaintenanceRunOptions): AsyncResult<MaintenanceReport> {
    return this.run(session, ['gc'], o);
  }

  /** Commit-graph write only. */
  commitGraph(
    session: RepositorySession,
    o?: MaintenanceRunOptions,
  ): AsyncResult<MaintenanceReport> {
    return this.run(session, ['commit-graph'], o);
  }

  /** LFS prune only. */
  lfsPrune(session: RepositorySession, o?: MaintenanceRunOptions): AsyncResult<MaintenanceReport> {
    return this.run(session, ['lfs-prune'], o);
  }

  /** Which tasks can run on `session` and the commit-graph state (read-only). */
  async capabilities(
    session: RepositorySession,
    o?: CallOptions,
  ): AsyncResult<MaintenanceCapabilities> {
    const supported: MaintenanceTask[] = [];
    let commitGraph: MaintenanceCapabilities['commitGraph'] = null;
    if (engineHas(session.engine, 'maintenance')) {
      supported.push('gc');
      if (!session.info.isShallow) {
        supported.push('commit-graph');
        const has = await session.engine.maintenance.hasCommitGraph(session.info, o);
        if (!has.ok) return has;
        commitGraph = has.value;
      }
    }
    const ordered = normalizeTasks([
      ...supported,
      ...(this.#extras?.runMaintenance === undefined ? [] : (['maintenance'] as const)),
      ...(this.#extras?.lfsPrune === undefined ? [] : (['lfs-prune'] as const)),
    ]);
    return ok({ supported: ordered.ok ? ordered.value : [], commitGraph });
  }
}

/** Dependencies of {@link createMaintenanceServices}. */
export interface MaintenanceServicesDeps {
  readonly executor: Pick<CommandExecutor, 'run'>;
  readonly clock: Pick<ClockPort, 'monotonic'>;
  readonly extras?: MaintenanceExtrasPort | undefined;
  /** Measures the object store before and after (omitted: sizes are not reported). */
  readonly fs?: Pick<FileSystemPort, 'readDir' | 'stat'> | undefined;
  readonly join?: ((a: string, b: string) => string) | undefined;
}

/** The service and the handler to register on the executor's registry. */
export interface MaintenanceServices {
  readonly maintenance: MaintenanceService;
  readonly handlers: readonly CommandHandler[];
}

/** Wires {@link MaintenanceService} and its handler. */
export function createMaintenanceServices(deps: MaintenanceServicesDeps): MaintenanceServices {
  return {
    maintenance: new MaintenanceService({ executor: deps.executor, extras: deps.extras }),
    handlers: [
      maintenanceRunHandler({
        clock: deps.clock,
        extras: deps.extras,
        fs: deps.fs,
        join: deps.join,
      }),
    ],
  };
}
