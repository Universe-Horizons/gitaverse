/**
 * Dependency-free structured logging. Sinks (pino, console, ring buffer) live in adapters and
 * hosts (ADR-0002 decision 13).
 */
import type { TimerSource } from './call-options.js';
import { redact, redactText } from './secret.js';

/** Severity levels, lowest first. */
export const logLevels = ['trace', 'debug', 'info', 'warn', 'error'] as const;

/** A severity, or `silent` to disable a logger. */
export type LogLevel = (typeof logLevels)[number] | 'silent';

/** One structured log record as handed to sinks. Message and fields are already redacted. */
export interface LogRecord {
  readonly level: (typeof logLevels)[number];
  readonly msg: string;
  /** Milliseconds from the logger's clock; absent when the logger has none (sinks stamp it). */
  readonly time?: number;
  /** Child-logger bindings merged with the call's fields (call fields win). */
  readonly fields: Readonly<Record<string, unknown>>;
}

/** Destination of log records. `write` must be cheap and must not block. */
export interface LoggerSink {
  write(record: LogRecord): void;
  flush?(): Promise<void>;
}

/** Structured logger. Never log per record in parsing hot paths (architecture.md §12). */
export interface Logger {
  /** A logger whose records include `bindings` (e.g. `repoId`, `correlationId`). */
  child(bindings: Readonly<Record<string, unknown>>): Logger;
  trace(msg: string, fields?: Readonly<Record<string, unknown>>): void;
  debug(msg: string, fields?: Readonly<Record<string, unknown>>): void;
  info(msg: string, fields?: Readonly<Record<string, unknown>>): void;
  warn(msg: string, fields?: Readonly<Record<string, unknown>>): void;
  error(msg: string, fields?: Readonly<Record<string, unknown>>): void;
}

/** Options of {@link createLogger}. */
export interface LoggerOptions {
  /** Stamps `LogRecord.time`. */
  readonly clock?: Pick<TimerSource, 'now'>;
}

const rank: Readonly<Record<LogLevel, number>> = {
  trace: 0,
  debug: 1,
  info: 2,
  warn: 3,
  error: 4,
  silent: 5,
};

/**
 * Creates a logger writing to every sink in `sinks`, dropping records below `level`.
 *
 * Message and fields are redacted before they reach a sink. Disabled levels cost one comparison.
 * If a sink throws, the other sinks still receive the record and the first error is rethrown.
 */
export function createLogger(
  sinks: readonly LoggerSink[],
  level: LogLevel,
  options: LoggerOptions = {},
): Logger {
  return makeLogger(sinks.slice(), rank[level], options.clock, {});
}

function makeLogger(
  sinks: readonly LoggerSink[],
  threshold: number,
  clock: Pick<TimerSource, 'now'> | undefined,
  bindings: Readonly<Record<string, unknown>>,
): Logger {
  const log = (
    lvl: (typeof logLevels)[number],
    msg: string,
    fields: Readonly<Record<string, unknown>> | undefined,
  ): void => {
    if (rank[lvl] < threshold || sinks.length === 0) return;
    const merged = fields === undefined ? bindings : { ...bindings, ...fields };
    // redact() of a plain object returns a plain object with the same keys.
    const safe = redact(merged) as Readonly<Record<string, unknown>>;
    const base = { level: lvl, msg: redactText(msg), fields: safe };
    const record: LogRecord = clock === undefined ? base : { ...base, time: clock.now() };
    let first: { readonly error: unknown } | undefined;
    for (const sink of sinks) {
      try {
        sink.write(record);
      } catch (e: unknown) {
        first ??= { error: e };
      }
    }
    if (first !== undefined) throw first.error;
  };
  return {
    child: (more) => makeLogger(sinks, threshold, clock, { ...bindings, ...more }),
    trace: (msg, fields) => {
      log('trace', msg, fields);
    },
    debug: (msg, fields) => {
      log('debug', msg, fields);
    },
    info: (msg, fields) => {
      log('info', msg, fields);
    },
    warn: (msg, fields) => {
      log('warn', msg, fields);
    },
    error: (msg, fields) => {
      log('error', msg, fields);
    },
  };
}
