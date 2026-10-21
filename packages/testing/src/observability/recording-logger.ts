/** {@link Logger} that keeps every record for assertions (redaction as in production). */
import { createLogger, type LogLevel, type LogRecord, type Logger } from '@git-averse/kernel';

/** Options of {@link RecordingLogger}. */
export interface RecordingLoggerOptions {
  /** Minimum level recorded (default `trace`: everything). */
  readonly level?: LogLevel;
}

/**
 * Records through the kernel's `createLogger`, so messages and fields are redacted exactly as
 * in production. Child loggers write into the parent's `records`.
 */
export class RecordingLogger implements Logger {
  readonly #records: LogRecord[];
  readonly #inner: Logger;

  constructor(opts: RecordingLoggerOptions = {}) {
    this.#records = [];
    const records = this.#records;
    this.#inner = createLogger([{ write: (r) => records.push(r) }], opts.level ?? 'trace');
  }

  /** Every record in order, across this logger and its children. */
  get records(): readonly LogRecord[] {
    return this.#records;
  }

  /** Messages of the records at `level` (all levels when absent). */
  messages(level?: LogRecord['level']): readonly string[] {
    return this.#records.filter((r) => level === undefined || r.level === level).map((r) => r.msg);
  }

  /** Records whose message equals `msg` (or matches it, for a RegExp). */
  find(msg: string | RegExp): readonly LogRecord[] {
    return this.#records.filter((r) => (typeof msg === 'string' ? r.msg === msg : msg.test(r.msg)));
  }

  /** Forgets every record. */
  clear(): void {
    this.#records.length = 0;
  }

  child(bindings: Readonly<Record<string, unknown>>): Logger {
    return this.#inner.child(bindings);
  }

  trace(msg: string, fields?: Readonly<Record<string, unknown>>): void {
    this.#inner.trace(msg, fields);
  }

  debug(msg: string, fields?: Readonly<Record<string, unknown>>): void {
    this.#inner.debug(msg, fields);
  }

  info(msg: string, fields?: Readonly<Record<string, unknown>>): void {
    this.#inner.info(msg, fields);
  }

  warn(msg: string, fields?: Readonly<Record<string, unknown>>): void {
    this.#inner.warn(msg, fields);
  }

  error(msg: string, fields?: Readonly<Record<string, unknown>>): void {
    this.#inner.error(msg, fields);
  }
}
