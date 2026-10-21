/**
 * The `maintenance.run` command: runs the selected tasks one after the other inside the write
 * lock (priority `maintenance`), reporting each task. A failing task does not stop the others.
 * Not undoable (`gc` and `commit-graph` only drop or rebuild unreachable data and caches).
 */
import type { RepositoryInfo } from '@git-averse/domain';
import { AppError, ok, type AsyncResult, type Result } from '@git-averse/kernel';
import {
  engineHas,
  type ClockPort,
  type FileSystemPort,
  type MaintenancePort,
} from '@git-averse/ports';

import type { CommandContext, CommandHandler } from '../commands/index.js';

import { directorySize } from './measure.js';
import type { MaintenanceExtrasPort } from './ports.js';
import {
  describeFailure,
  normalizeTasks,
  overallStatus,
  maintenanceParamsSchema,
  resolveOptions,
} from './tasks.js';
import {
  maintenanceCommandKind,
  type MaintenanceReport,
  type MaintenanceRunParams,
  type MaintenanceTask,
  type SkipReason,
  type TaskResult,
} from './types.js';

/** Collaborators of the handler. */
export interface MaintenanceHandlerDeps {
  readonly clock: Pick<ClockPort, 'monotonic'>;
  readonly extras?: MaintenanceExtrasPort | undefined;
  /** Measures the object store before and after (omitted: sizes are not reported). */
  readonly fs?: Pick<FileSystemPort, 'readDir' | 'stat'> | undefined;
  /** Path join for the measured directory (default: `/`-joined, fine for Node on every OS). */
  readonly join?: ((a: string, b: string) => string) | undefined;
}

function internalFailure(e: unknown): AppError {
  return AppError.create({
    code: 'Internal',
    message: { key: 'maintenance.internal', fallback: 'Maintenance failed unexpectedly.' },
    cause: e,
  });
}

type Outcome =
  | { readonly kind: 'done'; readonly details?: TaskResult['details'] }
  | { readonly kind: 'skipped'; readonly reason: SkipReason }
  | { readonly kind: 'failed'; readonly error: AppError };

function fromResult(r: Result<unknown>, details?: TaskResult['details']): Outcome {
  if (r.ok) return { kind: 'done', ...(details === undefined ? {} : { details }) };
  return { kind: 'failed', error: r.error };
}

async function runTask(
  ctx: CommandContext,
  deps: MaintenanceHandlerDeps,
  task: MaintenanceTask,
  p: MaintenanceRunParams,
): Promise<Outcome> {
  const info: RepositoryInfo = ctx.session.info;
  // `ctx.engine` always has every write port (the executor fills missing ones with a Null
  // object answering `Err(Unsupported)`), so presence is decided on the session's own engine.
  const port: MaintenancePort | undefined = engineHas(ctx.session.engine, 'maintenance')
    ? ctx.engine.maintenance
    : undefined;
  const o = { signal: ctx.signal, priority: 'maintenance' } as const;
  const opts = resolveOptions(p);
  switch (task) {
    case 'gc': {
      if (port === undefined) return { kind: 'skipped', reason: 'unsupported' };
      const gcOpts = {
        ...(opts.prune === undefined ? {} : { prune: opts.prune }),
        ...(opts.auto ? { auto: true } : {}),
      };
      return fromResult(await port.gc(info, gcOpts, o));
    }
    case 'commit-graph': {
      if (port === undefined) return { kind: 'skipped', reason: 'unsupported' };
      // git ignores the commit-graph of shallow repositories.
      if (info.isShallow) return { kind: 'skipped', reason: 'shallow' };
      const w = await port.writeCommitGraph(info, { changedPaths: opts.changedPaths }, o);
      if (!w.ok) return { kind: 'failed', error: w.error };
      const has = await port.hasCommitGraph(info, o);
      return has.ok
        ? {
            kind: 'done',
            details: { present: has.value.present, changedPaths: has.value.changedPaths },
          }
        : { kind: 'done' };
    }
    case 'maintenance': {
      const extras = deps.extras;
      if (extras?.runMaintenance === undefined) return { kind: 'skipped', reason: 'unsupported' };
      const r = await extras.runMaintenance(info, o);
      return r.ok ? fromResult(r, r.value.details) : fromResult(r);
    }
    case 'lfs-prune': {
      const extras = deps.extras;
      if (extras?.lfsPrune === undefined) return { kind: 'skipped', reason: 'unsupported' };
      const r = await extras.lfsPrune(info, o);
      return r.ok ? fromResult(r, r.value.details) : fromResult(r);
    }
  }
}

/** Executes `p` (already validated) and assembles the report. */
export async function executeMaintenance(
  ctx: CommandContext,
  deps: MaintenanceHandlerDeps,
  p: MaintenanceRunParams,
): AsyncResult<MaintenanceReport> {
  const tasks = normalizeTasks(p.tasks);
  if (!tasks.ok) return tasks;
  const clock = deps.clock;
  const started = clock.monotonic();
  const join = deps.join ?? ((a: string, b: string) => `${a}/${b}`);
  const objects = `${ctx.session.info.commonDir}/objects`;
  const measure = async (): Promise<number | undefined> => {
    if (deps.fs === undefined) return undefined;
    const r = await directorySize(deps.fs, objects, join, { signal: ctx.signal });
    return r.ok && r.value !== null ? r.value : undefined;
  };
  const before = await measure();
  const results: TaskResult[] = [];
  let cancelled = false;
  for (const task of tasks.value) {
    const t0 = clock.monotonic();
    if (cancelled || ctx.signal.aborted) {
      cancelled = true;
      results.push({ task, status: 'skipped', durationMs: 0, reason: 'cancelled' });
      continue;
    }
    ctx.progress({ phase: task, done: results.length, total: tasks.value.length });
    let out: Outcome;
    try {
      out = await runTask(ctx, deps, task, p);
    } catch (e: unknown) {
      out = { kind: 'failed', error: AppError.is(e) ? e : internalFailure(e) };
    }
    const durationMs = Math.max(0, Math.round(clock.monotonic() - t0));
    if (out.kind === 'failed' && out.error.code === 'Cancelled') {
      cancelled = true;
      results.push({ task, status: 'skipped', durationMs, reason: 'cancelled' });
    } else if (out.kind === 'failed') {
      ctx.logger.warn('maintenance.task.failed', { task, code: out.error.code });
      results.push({ task, status: 'failed', durationMs, error: describeFailure(out.error) });
    } else if (out.kind === 'skipped') {
      results.push({ task, status: 'skipped', durationMs, reason: out.reason });
    } else {
      results.push({
        task,
        status: 'done',
        durationMs,
        ...(out.details === undefined ? {} : { details: out.details }),
      });
    }
  }
  const after = cancelled ? undefined : await measure();
  return ok({
    status: overallStatus(results, cancelled),
    tasks: results,
    durationMs: Math.max(0, Math.round(clock.monotonic() - started)),
    ...(before === undefined ? {} : { objectsBytesBefore: before }),
    ...(after === undefined || before === undefined ? {} : { objectsBytesAfter: after }),
  });
}

/** The pipeline handler of `maintenance.run`. */
export function maintenanceRunHandler(deps: MaintenanceHandlerDeps): CommandHandler {
  const handler = {
    type: maintenanceCommandKind,
    kind: 'maintenance' as const,
    undoable: false,
    // Engines kill the git process on abort; `gc` can run for minutes.
    cancellable: 'kill' as const,
    schema: maintenanceParamsSchema,
    describe: (p: MaintenanceRunParams) => ({
      key: 'maintenance.run',
      fallback: 'Maintenance: {tasks}',
      params: { tasks: p.tasks.join(', ') },
    }),
    touches: () => ['objects', 'refs'] as const,
    refsTouched: () => [] as const,
    discardsWorktree: () => false as const,
    preconditions: () => Promise.resolve(ok([])),
    execute: (ctx: CommandContext, p: MaintenanceRunParams) => executeMaintenance(ctx, deps, p),
  };
  // Same members; only the kind literal is outside the pipeline's closed `CommandKind` union.
  return handler as unknown as CommandHandler;
}
