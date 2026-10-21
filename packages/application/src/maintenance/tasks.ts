/** Pure parts of the maintenance service: task selection, option validation, report assembly. */
import { z } from 'zod';

import { AppError, err, ok, type Result } from '@git-averse/kernel';

import { redactString } from './sanitize.js';
import {
  maintenanceTasks,
  type MaintenanceOptions,
  type MaintenanceRunParams,
  type MaintenanceStatus,
  type MaintenanceTask,
  type TaskResult,
} from './types.js';

/** Builds a `maintenance.*` `InvalidArgument`. */
export function invalid<T = never>(key: string, fallback: string, details = {}): Result<T> {
  return err(
    AppError.create({
      code: 'InvalidArgument',
      message: { key: `maintenance.${key}`, fallback },
      details,
    }),
  );
}

/**
 * Runs in this order: `maintenance` first (git's own housekeeping), then `gc` (repacks), then
 * the commit-graph (so it describes the repacked store), then LFS pruning. Duplicates collapse.
 */
export function normalizeTasks(
  tasks: readonly MaintenanceTask[],
): Result<readonly MaintenanceTask[]> {
  if (tasks.length === 0) return invalid('noTasks', 'Choose at least one maintenance task.');
  const wanted = new Set<string>();
  for (const t of tasks) {
    // Widening to string: callers may pass unchecked input across the API boundary.
    if (!(maintenanceTasks as readonly string[]).includes(t)) {
      return invalid('unknownTask', 'This maintenance task is not known.', {
        task: JSON.stringify(t),
      });
    }
    wanted.add(t);
  }
  return ok(maintenanceTasks.filter((t) => wanted.has(t)));
}

/** `now`, `never`, or `<n>.<unit>.ago`: the only `--prune` values accepted (no option injection). */
const pruneExpiry = /^(?:now|never|\d{1,6}\.(?:second|minute|hour|day|week|month|year)s?\.ago)$/;

/** Whether `s` is a safe `gc --prune` value. */
export function isValidPrune(s: string): boolean {
  return pruneExpiry.test(s);
}

/** Zod schema of the command parameters (also the API boundary's validation). */
export const maintenanceParamsSchema = z
  .object({
    tasks: z
      .array(z.enum(maintenanceTasks))
      .min(1)
      .max(maintenanceTasks.length * 4),
    gc: z
      .object({
        prune: z.string().refine(isValidPrune, 'now, never or <n>.<unit>.ago').optional(),
        auto: z.boolean().optional(),
      })
      .strict()
      .optional(),
    commitGraph: z.object({ changedPaths: z.boolean().optional() }).strict().optional(),
  })
  .strict();

/** Validates raw parameters. */
export function parseParams(raw: unknown): Result<MaintenanceRunParams> {
  const r = maintenanceParamsSchema.safeParse(raw);
  if (!r.success) {
    return invalid('invalidParams', 'These maintenance options are not valid.', {
      issues: r.error.issues.slice(0, 5).map((i) => `${i.path.join('.')}: ${i.message}`),
    });
  }
  // The schema accepts exactly the fields of MaintenanceRunParams.
  return ok(r.data as MaintenanceRunParams);
}

/** The error of a failed task as report data (message redacted, bounded). */
export function describeFailure(e: AppError): NonNullable<TaskResult['error']> {
  return {
    code: e.code,
    key: e.message.key,
    message: redactString(e.message.fallback).slice(0, 500),
  };
}

/** The overall status of `results`. */
export function overallStatus(
  results: readonly TaskResult[],
  cancelled: boolean,
): MaintenanceStatus {
  if (cancelled) return 'cancelled';
  const done = results.filter((r) => r.status === 'done').length;
  const failed = results.filter((r) => r.status === 'failed').length;
  if (failed > 0) return done > 0 ? 'partial' : 'failed';
  return done > 0 ? 'ok' : 'nothingToDo';
}

/** Option defaults, resolved. */
export function resolveOptions(o: MaintenanceOptions): {
  readonly prune: string | undefined;
  readonly auto: boolean;
  readonly changedPaths: boolean;
} {
  return {
    prune: o.gc?.prune,
    auto: o.gc?.auto ?? false,
    changedPaths: o.commitGraph?.changedPaths ?? true,
  };
}
