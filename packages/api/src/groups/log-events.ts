/**
 * Forwarding of log records as `log` events: a `LoggerSink` the host adds to its logger, read by
 * the read method group.
 */
import type { LogLevel, LogRecord, LoggerSink, Release } from '@git-averse/kernel';

/** A source of log records. */
export interface LogSource {
  on(fn: (record: LogRecord) => void): Release;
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
 * A `LoggerSink` that republishes records at or above `level` to its listeners (additive).
 * Records written while a listener runs are not republished, so a listener that logs (e.g.
 * the server warning about a dropped event) cannot loop.
 */
export class LogEventSink implements LoggerSink, LogSource {
  readonly #listeners = new Set<(record: LogRecord) => void>();
  readonly #level: LogLevel;
  #forwarding = false;

  constructor(level: LogLevel = 'info') {
    this.#level = level;
  }

  write(record: LogRecord): void {
    if (this.#forwarding || rank[record.level] < rank[this.#level]) return;
    this.#forwarding = true;
    try {
      for (const fn of [...this.#listeners]) fn(record);
    } finally {
      this.#forwarding = false;
    }
  }

  on(fn: (record: LogRecord) => void): Release {
    const listener = (record: LogRecord): void => {
      fn(record);
    };
    this.#listeners.add(listener);
    return {
      release: () => {
        this.#listeners.delete(listener);
      },
    };
  }
}
