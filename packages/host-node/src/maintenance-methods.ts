/**
 * The maintenance method group (lead integration, Round 2): M-49's `MaintenanceService` and
 * `DiagnosticsService` had no API group, so the host serves them (F-070, F-148):
 *
 * - `maintenance.capabilities { repoId }`: the tasks that can run and the commit-graph state;
 * - `maintenance.run { repoId, tasks, gc?, commitGraph? }`: the `maintenance.run` command
 *   (journaled, not undoable; `op.*` events of the local group; the correlation id is the
 *   operation id, so `commands.cancel` reaches it) answering the structured report;
 * - `diagnostics.export { minLevel?, includeLogs?, maxBytes? }`: the redacted diagnostics bundle
 *   as JSON text (oldest logs dropped until it fits `maxBytes`).
 */
import { z } from 'zod';

import { defineMethod, type MethodGroup, type RequestContext } from '@git-averse/api';
import {
  maintenanceParamsSchema,
  maintenanceTasks,
  serializeBundle,
  type DiagnosticsService,
  type MaintenanceService,
  type RepositoryRegistry,
  type RepositorySession,
} from '@git-averse/application';
import { parseRepoId } from '@git-averse/domain';
import { AppError, err, logLevels, ok, type Result } from '@git-averse/kernel';

/** Method names of {@link maintenanceMethods}. */
export const maintenanceMethodNames = [
  'maintenance.capabilities',
  'maintenance.run',
  'diagnostics.export',
] as const;

const repoIdParam = z.string().min(1).max(256);
const taskSchema = z.enum(maintenanceTasks);

const taskResultSchema = z.object({
  task: taskSchema,
  status: z.enum(['done', 'failed', 'skipped']),
  durationMs: z.number(),
  reason: z.enum(['unsupported', 'shallow', 'cancelled']).optional(),
  error: z.object({ code: z.string(), key: z.string(), message: z.string() }).optional(),
  details: z.record(z.union([z.string(), z.number(), z.boolean()])).optional(),
});

/** Wire schemas of the group. */
export const maintenanceSchemas = {
  'maintenance.capabilities': {
    params: z.object({ repoId: repoIdParam }).strict(),
    result: z.object({
      supported: z.array(taskSchema),
      commitGraph: z.object({ present: z.boolean(), changedPaths: z.boolean() }).nullable(),
    }),
  },
  'maintenance.run': {
    params: maintenanceParamsSchema.extend({ repoId: repoIdParam }).strict(),
    result: z.object({
      opId: z.string(),
      report: z.object({
        status: z.enum(['ok', 'partial', 'failed', 'nothingToDo', 'cancelled']),
        tasks: z.array(taskResultSchema),
        durationMs: z.number(),
        objectsBytesBefore: z.number().optional(),
        objectsBytesAfter: z.number().optional(),
      }),
    }),
  },
  'diagnostics.export': {
    params: z
      .object({
        minLevel: z.enum(logLevels).optional(),
        includeLogs: z.boolean().optional(),
        maxBytes: z
          .number()
          .int()
          .min(64 * 1024)
          .max(64 * 1024 * 1024)
          .optional(),
      })
      .strict(),
    result: z.object({ json: z.string(), bytes: z.number().int() }),
  },
} as const;

/** Dependencies of {@link maintenanceMethods}. */
export interface MaintenanceMethodsDeps {
  readonly maintenance: Pick<MaintenanceService, 'run' | 'capabilities'>;
  readonly diagnostics: Pick<DiagnosticsService, 'export'>;
  readonly sessions: Pick<RepositoryRegistry, 'get'>;
}

/** The maintenance and diagnostics methods. */
export function maintenanceMethods(deps: MaintenanceMethodsDeps): MethodGroup {
  const sessionOf = (repoId: string): Result<RepositorySession> => {
    const id = parseRepoId(repoId);
    if (!id.ok) return id;
    const session = deps.sessions.get(id.value);
    if (session !== undefined) return ok(session);
    return err(
      AppError.create({
        code: 'NotFound',
        message: {
          key: 'error.api.repoNotOpen',
          fallback: 'The repository {repoId} is not open.',
          params: { repoId },
        },
      }),
    );
  };
  const enc = new TextEncoder();
  return {
    name: 'maintenance',
    methods: {
      'maintenance.capabilities': defineMethod(
        maintenanceSchemas['maintenance.capabilities'],
        async (ctx: RequestContext, p) => {
          const session = sessionOf(p.repoId);
          if (!session.ok) return session;
          const r = await deps.maintenance.capabilities(session.value, ctx.options);
          return r.ok
            ? ok({ supported: [...r.value.supported], commitGraph: r.value.commitGraph })
            : r;
        },
      ),
      'maintenance.run': defineMethod(
        maintenanceSchemas['maintenance.run'],
        async (ctx: RequestContext, p) => {
          const session = sessionOf(p.repoId);
          if (!session.ok) return session;
          const { tasks } = p;
          // Exact optional properties: only the fields the client sent.
          const gc =
            p.gc === undefined
              ? undefined
              : {
                  ...(p.gc.prune === undefined ? {} : { prune: p.gc.prune }),
                  ...(p.gc.auto === undefined ? {} : { auto: p.gc.auto }),
                };
          const commitGraph =
            p.commitGraph?.changedPaths === undefined
              ? p.commitGraph === undefined
                ? undefined
                : {}
              : { changedPaths: p.commitGraph.changedPaths };
          const r = await deps.maintenance.run(session.value, tasks, {
            ...ctx.options,
            opId: ctx.correlationId,
            ...(gc === undefined ? {} : { gc }),
            ...(commitGraph === undefined ? {} : { commitGraph }),
          });
          if (!r.ok) return r;
          return ok({
            opId: ctx.correlationId,
            report: { ...r.value, tasks: r.value.tasks.map((t) => ({ ...t })) },
          });
        },
      ),
      'diagnostics.export': defineMethod(
        maintenanceSchemas['diagnostics.export'],
        async (ctx: RequestContext, p) => {
          const bundle = await deps.diagnostics.export({
            ...ctx.options,
            ...(p.minLevel === undefined ? {} : { minLevel: p.minLevel }),
            ...(p.includeLogs === undefined ? {} : { includeLogs: p.includeLogs }),
          });
          if (!bundle.ok) return bundle;
          const json = serializeBundle(bundle.value, p.maxBytes);
          if (!json.ok) return json;
          return ok({ json: json.value, bytes: enc.encode(json.value).byteLength });
        },
      ),
    },
  };
}

/** The method table of {@link maintenanceMethods} (for typed clients). */
export type MaintenanceMethods = {
  [K in keyof typeof maintenanceSchemas]: {
    params: z.input<(typeof maintenanceSchemas)[K]['params']>;
    result: z.infer<(typeof maintenanceSchemas)[K]['result']>;
  };
};
