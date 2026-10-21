/**
 * Option resolution of `createCore`: defaults (app data directory, log level, limits) and their
 * validation. Pure (no I/O), so every platform's defaults are unit-testable with a `FakeEnv`.
 */
import { posix, win32 } from 'node:path';

import { defaultApiLimits, type ApiLimits } from '@git-averse/api';
import { defaultMaxConcurrent } from '@git-averse/git-cli-exec';
import { AppError, err, logLevels, ok, type LogLevel, type Result } from '@git-averse/kernel';
import type { EnvPort } from '@git-averse/ports';

import { isOneOf } from './util.js';

/** Resource limits of a core (architecture.md section 9). */
export interface CoreLimits {
  /** Git processes running at once (scheduler budget). */
  readonly maxConcurrentGit: number;
  /** Scheduler slots only `interactive` requests may use. */
  readonly reservedInteractive: number;
  /** Git processes running at once for one repository. */
  readonly perRepoMax: number;
  /** Bytes shared by every session's diff and blob caches. */
  readonly cacheBytes: number;
  /** Long-lived `cat-file` processes across all repositories. */
  readonly maxCatFileProcesses: number;
  /** `cat-file` processes alive at once in one repository's pool. */
  readonly catFilePerRepo: number;
  /** An idle `cat-file` process is stopped after this long. */
  readonly catFileIdleMs: number;
  /** Objects up to this size are read through the pool. */
  readonly catFileInlineMaxBytes: number;
  /** A hidden session becomes `background` after this long. */
  readonly backgroundAfterMs: number;
  /** How long `dispose()` waits for git processes to end after cancelling them. */
  readonly shutdownGraceMs: number;
  /** Rows window and event throttling of the API server. */
  readonly api: ApiLimits;
}

/** Overrides accepted by `createCore`; `api` may be partial too. */
export type CoreLimitsInput = Partial<Omit<CoreLimits, 'api'>> & {
  readonly api?: Partial<ApiLimits>;
};

/** Name of the per-user directory (`~/.config/git-averse`, ...). */
export const appName = 'git-averse';

/** Environment variable that sets the log level when the option is absent. */
export const logLevelEnvVar = 'GIT_AVERSE_LOG';

/** Log level when neither option nor environment sets one. */
export const defaultLogLevel: LogLevel = 'warn';

const MiB = 1024 * 1024;

/** The limits of `env` (architecture.md section 9.2: scheduler budget by CPU count). */
export function defaultCoreLimits(env: EnvPort): CoreLimits {
  const maxConcurrentGit = defaultMaxConcurrent(env);
  const reservedInteractive = maxConcurrentGit >= 3 ? 1 : 0;
  return Object.freeze({
    maxConcurrentGit,
    reservedInteractive,
    perRepoMax: maxConcurrentGit,
    cacheBytes: 256 * MiB,
    maxCatFileProcesses: Math.min(8, Math.max(2, Math.floor(env.cpuCount))),
    catFilePerRepo: 2,
    catFileIdleMs: 30_000,
    catFileInlineMaxBytes: MiB,
    backgroundAfterMs: 60_000,
    shutdownGraceMs: 5000,
    api: defaultApiLimits,
  });
}

/** What `createCore` needs after defaults are applied. */
export interface CoreConfig {
  readonly appDataDir: string;
  /** Directory of the JSON document store. */
  readonly stateDir: string;
  readonly logLevel: LogLevel;
  readonly limits: CoreLimits;
}

/** The subset of `CoreOptions` that resolution reads. */
export interface ConfigInput {
  readonly appDataDir?: string;
  readonly logLevel?: LogLevel;
  readonly limits?: CoreLimitsInput;
}

function invalid(field: string, why: string): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: {
      key: 'error.host.invalidOption',
      fallback: 'Invalid core option {field}: {why}.',
      params: { field, why },
    },
    details: { field },
  });
}

function isLogLevel(x: string): x is LogLevel {
  return x === 'silent' || isOneOf(logLevels, x);
}

const integerFields = [
  'maxConcurrentGit',
  'perRepoMax',
  'maxCatFileProcesses',
  'catFilePerRepo',
] as const;
const nonNegativeFields = [
  'reservedInteractive',
  'cacheBytes',
  'catFileIdleMs',
  'catFileInlineMaxBytes',
  'backgroundAfterMs',
  'shutdownGraceMs',
] as const;

function checkLimits(l: CoreLimits): AppError | undefined {
  for (const f of integerFields) {
    if (!Number.isSafeInteger(l[f]) || l[f] < 1)
      return invalid(`limits.${f}`, 'must be an integer of at least 1');
  }
  for (const f of nonNegativeFields) {
    if (!Number.isFinite(l[f]) || l[f] < 0)
      return invalid(`limits.${f}`, 'must be a non-negative number');
  }
  if (!Number.isSafeInteger(l.reservedInteractive)) {
    return invalid('limits.reservedInteractive', 'must be an integer');
  }
  if (l.reservedInteractive >= l.maxConcurrentGit) {
    return invalid('limits.reservedInteractive', 'must be smaller than maxConcurrentGit');
  }
  if (!(l.catFileIdleMs > 0)) return invalid('limits.catFileIdleMs', 'must be positive');
  if (!Number.isSafeInteger(l.catFileInlineMaxBytes)) {
    return invalid('limits.catFileInlineMaxBytes', 'must be an integer');
  }
  if (
    !Number.isSafeInteger(l.api.maxWindowRows) ||
    l.api.maxWindowRows < 1 ||
    l.api.maxWindowRows > 1000
  ) {
    return invalid('limits.api.maxWindowRows', 'must be an integer from 1 to 1000');
  }
  for (const f of ['progressThrottleMs', 'changedCoalesceMs'] as const) {
    if (!Number.isFinite(l.api[f]) || l.api[f] < 0) {
      return invalid(`limits.api.${f}`, 'must be a non-negative number');
    }
  }
  return undefined;
}

/**
 * Applies the defaults: `appDataDir` from the environment, `logLevel` from
 * `GIT_AVERSE_LOG` or `warn`, limits from the CPU count.
 *
 * @returns Err `InvalidArgument` naming the offending option.
 */
export function resolveCoreConfig(input: ConfigInput, env: EnvPort): Result<CoreConfig> {
  const fromEnv = env.get(logLevelEnvVar);
  let logLevel: LogLevel;
  if (input.logLevel !== undefined) {
    // Typed callers cannot get this wrong; plain JavaScript hosts can.
    if (!isLogLevel(input.logLevel)) {
      return err(invalid('logLevel', `"${String(input.logLevel)}" is not a log level`));
    }
    logLevel = input.logLevel;
  } else {
    const fromEnvLower = fromEnv?.toLowerCase() ?? '';
    if (fromEnvLower === '') logLevel = defaultLogLevel;
    else if (isLogLevel(fromEnvLower)) logLevel = fromEnvLower;
    else return err(invalid(logLevelEnvVar, `"${fromEnv ?? ''}" is not a log level`));
  }
  const appDataDir = input.appDataDir ?? env.appDataDir;
  if (appDataDir === '') return err(invalid('appDataDir', 'must not be empty'));
  const base = defaultCoreLimits(env);
  const { api: apiInput, ...rest } = input.limits ?? {};
  const merged: CoreLimits = {
    ...base,
    ...Object.fromEntries(Object.entries<unknown>(rest).filter(([, v]) => v !== undefined)),
    api: { ...base.api, ...apiInput },
  };
  // A limits override of the budget alone must not trip over the derived reserved slots.
  const limits: CoreLimits =
    rest.reservedInteractive === undefined && merged.reservedInteractive >= merged.maxConcurrentGit
      ? { ...merged, reservedInteractive: Math.max(0, merged.maxConcurrentGit - 1) }
      : merged;
  const bad = checkLimits(limits);
  if (bad !== undefined) return err(bad);
  const path = env.platform === 'win32' ? win32 : posix;
  return ok(
    Object.freeze({
      appDataDir,
      stateDir: path.join(appDataDir, 'state'),
      logLevel,
      limits: Object.freeze(limits),
    }),
  );
}
