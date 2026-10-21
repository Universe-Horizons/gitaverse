/**
 * Diagnostics export (F-148): a redacted, bounded JSON-safe bundle of the recent log records
 * (ring buffer), the host's health checks (`doctor`), the process scheduler and resource governor
 * statistics and a summary of the open repositories. Everything passes through `sanitize`:
 * secrets and credential URLs are redacted, the home directory becomes `~`, sizes are capped.
 * A source that fails is reported in `warnings` and never fails the export.
 */
import {
  AppError,
  err,
  logLevels,
  ok,
  type AsyncResult,
  type CallOptions,
  type LogRecord,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import type { RepositorySession } from '../session/index.js';

import { sanitize, type Safe } from './sanitize.js';

/** The bundle format version; bumped when its shape changes incompatibly. */
export const diagnosticsSchemaVersion = 1;

type Level = (typeof logLevels)[number];

/** One health check (shape of the host's `DoctorCheck`). */
export interface DiagnosticsCheck {
  readonly id: string;
  readonly ok: boolean;
  readonly message?: unknown;
  readonly details?: unknown;
}

/** Anything with a `stats` member or method (`ProcessScheduler`, `ResourceGovernor`, ...). */
export type StatsSource = { readonly stats: unknown } | { stats(): unknown };

/** The parts of a session the export reads. */
export type DiagnosticSession = Pick<
  RepositorySession,
  'id' | 'info' | 'visibility' | 'generations'
> & {
  readonly refresh?: { readonly stats: unknown };
  readonly caches?: { readonly stats: unknown };
};

/** Dependencies of {@link DiagnosticsService}; every source is optional. */
export interface DiagnosticsDeps {
  readonly clock: Pick<ClockPort, 'now'>;
  /** The last log records, oldest first (`RingBufferSink` fits). */
  readonly logs?: { snapshot(): readonly LogRecord[] };
  /** Host health checks (`doctorChecks`), including the git installation. */
  readonly doctor?: (o?: CallOptions) => AsyncResult<readonly DiagnosticsCheck[]>;
  readonly scheduler?: StatsSource;
  readonly governor?: StatsSource;
  /** The open sessions (`RepositoryRegistry.list`). */
  readonly sessions?: () => readonly DiagnosticSession[];
  /** Application name and version, platform. */
  readonly app?: Readonly<Record<string, string | number | boolean>>;
  /** Replaced by `~` everywhere (the user's home directory). */
  readonly homeDir?: string;
  /** Log records included at most (default 2000, newest kept). */
  readonly maxLogRecords?: number;
}

/** Options of {@link DiagnosticsService.export}. */
export interface DiagnosticsOptions extends CallOptions {
  /** Lowest level included (default `debug`). */
  readonly minLevel?: Level;
  /** Overrides the default cap on log records. */
  readonly maxLogRecords?: number;
  /** Leave the logs out. */
  readonly includeLogs?: boolean;
}

/** One log record in the bundle. */
export interface BundleLogRecord {
  readonly level: Level;
  readonly msg: string;
  readonly time?: number;
  readonly fields: Safe;
}

/** The diagnostics bundle. Plain JSON. */
export interface DiagnosticsBundle {
  readonly schema: typeof diagnosticsSchemaVersion;
  readonly createdAt: number;
  readonly app: Safe;
  readonly logs: {
    /** Records in the buffer before filtering. */
    readonly available: number;
    readonly included: number;
    readonly records: readonly BundleLogRecord[];
  };
  readonly doctor: Safe;
  readonly scheduler: Safe;
  readonly governor: Safe;
  readonly repositories: readonly Safe[];
  /** Sources that could not be read. */
  readonly warnings: readonly string[];
}

const defaultMaxLogRecords = 2000;
const rank = (l: Level): number => logLevels.indexOf(l);

function readStats(s: StatsSource): unknown {
  // Both union members have a `stats`; a method is called with its receiver.
  const holder: { readonly stats: unknown } = s;
  const v = holder.stats;
  if (typeof v !== 'function') return v;
  const out: unknown = Reflect.apply(v, s, []);
  return out;
}

/** Builds {@link DiagnosticsBundle}s. */
export class DiagnosticsService {
  readonly #deps: DiagnosticsDeps;

  constructor(deps: DiagnosticsDeps) {
    this.#deps = deps;
  }

  /**
   * @returns the bundle; Err `Cancelled` when `o.signal` aborts. Individual sources failing are
   *   `warnings`, not errors.
   */
  async export(o: DiagnosticsOptions = {}): AsyncResult<DiagnosticsBundle> {
    const d = this.#deps;
    const stopped = (): boolean => o.signal?.aborted === true;
    if (stopped()) return err(AppError.cancelled());
    const home = d.homeDir;
    const clean = (v: unknown): Safe => sanitize(v, { home });
    const cleanText = (s: string): string => {
      const r = sanitize(s, { home });
      return typeof r === 'string' ? r : '';
    };
    const warnings: string[] = [];
    const guard = <T>(name: string, f: () => T, fallback: T): T => {
      try {
        return f();
      } catch (e: unknown) {
        warnings.push(`${name}: ${AppError.is(e) ? e.code : 'failed'}`);
        return fallback;
      }
    };

    // Logs
    const logs = o.includeLogs === false ? undefined : d.logs;
    const cap = Math.max(0, Math.floor(o.maxLogRecords ?? d.maxLogRecords ?? defaultMaxLogRecords));
    const min = rank(o.minLevel ?? 'debug');
    const all = logs === undefined ? [] : guard('logs', () => logs.snapshot(), []);
    const filtered = all.filter((r) => rank(r.level) >= min);
    const kept = cap === 0 ? [] : filtered.slice(-cap);
    const records: BundleLogRecord[] = kept.map((r) => ({
      level: r.level,
      msg: cleanText(r.msg),
      ...(r.time === undefined ? {} : { time: r.time }),
      fields: clean(r.fields),
    }));

    // Doctor
    let doctor: Safe = [];
    const doctorSource = d.doctor;
    if (doctorSource !== undefined) {
      try {
        const r = await doctorSource(o);
        if (stopped()) return err(AppError.cancelled());
        if (r.ok) doctor = clean(r.value);
        else if (r.error.code === 'Cancelled') return err(r.error);
        else warnings.push(`doctor: ${r.error.code}`);
      } catch (e: unknown) {
        warnings.push(`doctor: ${AppError.is(e) ? e.code : 'failed'}`);
      }
    }

    const schedulerSource = d.scheduler;
    const scheduler =
      schedulerSource === undefined
        ? null
        : guard('scheduler', () => clean(readStats(schedulerSource)), null);
    const governorSource = d.governor;
    const governor =
      governorSource === undefined
        ? null
        : guard('governor', () => clean(readStats(governorSource)), null);
    const sessionsSource = d.sessions;
    const repositories =
      sessionsSource === undefined
        ? []
        : guard(
            'sessions',
            () =>
              sessionsSource().map((s) =>
                clean({
                  id: s.id,
                  visibility: s.visibility,
                  bare: s.info.isBare,
                  shallow: s.info.isShallow,
                  objectFormat: s.info.objectFormat,
                  worktree: s.info.worktree,
                  gitDir: s.info.gitDir,
                  refresh: s.refresh === undefined ? undefined : readStats(s.refresh),
                  caches: s.caches === undefined ? undefined : readStats(s.caches),
                }),
              ),
            [],
          );

    if (stopped()) return err(AppError.cancelled());
    return ok({
      schema: diagnosticsSchemaVersion,
      createdAt: d.clock.now(),
      app: clean(d.app ?? {}),
      logs: { available: all.length, included: records.length, records },
      doctor,
      scheduler,
      governor,
      repositories,
      warnings,
    });
  }
}

/**
 * `bundle` as pretty JSON of at most `maxBytes` UTF-8 bytes: the oldest log records are dropped
 * until it fits (the counts in `logs` stay truthful). Err `InvalidArgument` when even a bundle
 * without logs is too large.
 */
export function serializeBundle(
  bundle: DiagnosticsBundle,
  maxBytes = 5 * 1024 * 1024,
): Result<string> {
  const enc = new TextEncoder();
  let records = bundle.logs.records;
  for (;;) {
    const candidate: DiagnosticsBundle = {
      ...bundle,
      logs: { ...bundle.logs, included: records.length, records },
    };
    const json = JSON.stringify(candidate, null, 2);
    if (enc.encode(json).byteLength <= maxBytes) return ok(json);
    if (records.length === 0) {
      return err(
        AppError.create({
          code: 'InvalidArgument',
          message: {
            key: 'maintenance.bundleTooLarge',
            fallback: 'The diagnostics bundle is too large even without logs.',
          },
        }),
      );
    }
    records = records.slice(Math.ceil(records.length / 4));
  }
}
