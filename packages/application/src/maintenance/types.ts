/**
 * Records of the maintenance service: tasks, options, per-task results and the report. Plain,
 * immutable, JSON-serialisable data (command parameters and results are journaled/serialised).
 */

/** Every maintenance task, in the canonical order they run (see `normalizeTasks`). */
export const maintenanceTasks = ['maintenance', 'gc', 'commit-graph', 'lfs-prune'] as const;

/**
 * - `maintenance`: `git maintenance run` (the tasks git's own configuration enables).
 * - `gc`: `git gc [--prune=<expiry>] [--auto]`.
 * - `commit-graph`: `git commit-graph write --reachable [--changed-paths]`.
 * - `lfs-prune`: `git lfs prune`.
 */
export type MaintenanceTask = (typeof maintenanceTasks)[number];

/** Options of the tasks. */
export interface MaintenanceOptions {
  readonly gc?: {
    /** Expiry for unreachable objects: `now`, `never` or `<n>.<unit>.ago` (git's approxidate subset). */
    readonly prune?: string;
    /** Only when git thinks it is worth it (`gc --auto`). */
    readonly auto?: boolean;
  };
  readonly commitGraph?: {
    /** Write changed-path Bloom filters (default true). */
    readonly changedPaths?: boolean;
  };
}

/** Parameters of the `maintenance.run` command. */
export interface MaintenanceRunParams extends MaintenanceOptions {
  readonly tasks: readonly MaintenanceTask[];
}

/** Why a task did not run. */
export type SkipReason = 'unsupported' | 'shallow' | 'cancelled';

/** The outcome of one task. */
export interface TaskResult {
  readonly task: MaintenanceTask;
  readonly status: 'done' | 'failed' | 'skipped';
  readonly durationMs: number;
  /** Set when `status` is `skipped`. */
  readonly reason?: SkipReason;
  /** Set when `status` is `failed`; redacted. */
  readonly error?: {
    readonly code: string;
    readonly key: string;
    readonly message: string;
  };
  /** Task-specific facts (`changedPaths` after a commit-graph write, `pruned` for LFS). */
  readonly details?: Readonly<Record<string, string | number | boolean>>;
}

/**
 * - `ok`: every task that could run, ran.
 * - `partial`: some tasks failed, some succeeded.
 * - `failed`: tasks failed and none succeeded.
 * - `nothingToDo`: every task was skipped (not supported here).
 * - `cancelled`: cancelled; tasks not reached are `skipped` with reason `cancelled`.
 */
export type MaintenanceStatus = 'ok' | 'partial' | 'failed' | 'nothingToDo' | 'cancelled';

/** Result of `MaintenanceService.run`. */
export interface MaintenanceReport {
  readonly status: MaintenanceStatus;
  /** One entry per requested task, in execution order. */
  readonly tasks: readonly TaskResult[];
  readonly durationMs: number;
  /** Bytes in the object store before and after, when it could be measured. */
  readonly objectsBytesBefore?: number;
  readonly objectsBytesAfter?: number;
}

/** Result map of the command kind (`CommandResults`-style). */
export const maintenanceCommandKind = 'maintenance.run' as const;
