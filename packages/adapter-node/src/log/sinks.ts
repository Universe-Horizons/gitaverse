/** Logger sinks: pino (async destination), console (stderr) and an in-memory ring buffer. */
import pino from 'pino';

import {
  invariant,
  logLevels,
  type LogLevel,
  type LogRecord,
  type LoggerSink,
} from '@git-averse/kernel';

const levelRank = (level: LogLevel): number =>
  level === 'silent' ? logLevels.length : logLevels.indexOf(level);

/**
 * Keeps the last `capacity` records in memory (diagnostics export, `doctor`). `write` is O(1).
 */
export class RingBufferSink implements LoggerSink {
  readonly #capacity: number;
  readonly #buffer: (LogRecord | undefined)[];
  #next = 0;
  #count = 0;

  /** @param capacity maximum records kept; a positive integer. */
  constructor(capacity: number) {
    invariant(
      Number.isSafeInteger(capacity) && capacity > 0,
      'RingBufferSink capacity must be a positive integer',
    );
    this.#capacity = capacity;
    this.#buffer = new Array<LogRecord | undefined>(capacity).fill(undefined);
  }

  write(record: LogRecord): void {
    this.#buffer[this.#next] = record;
    this.#next = (this.#next + 1) % this.#capacity;
    if (this.#count < this.#capacity) this.#count++;
  }

  /** The kept records, oldest first (a copy). */
  snapshot(): readonly LogRecord[] {
    const out: LogRecord[] = [];
    const start = (this.#next - this.#count + this.#capacity) % this.#capacity;
    for (let i = 0; i < this.#count; i++) {
      const r = this.#buffer[(start + i) % this.#capacity];
      if (r !== undefined) out.push(r);
    }
    return out;
  }

  /** Drops every kept record. */
  clear(): void {
    this.#buffer.fill(undefined);
    this.#next = 0;
    this.#count = 0;
  }
}

/** Where {@link ConsoleLoggerSink} writes. */
export interface TextStream {
  write(text: string): unknown;
}

/** Options of {@link ConsoleLoggerSink}. */
export interface ConsoleLoggerSinkOptions {
  /** Default `process.stderr` (stdout is reserved for command output such as `--json`). */
  readonly stream?: TextStream;
  /** Records below this level are dropped (default: everything the logger passes). */
  readonly level?: LogLevel;
}

function safeJson(value: unknown): string {
  try {
    return JSON.stringify(value, (_k, v: unknown) => (typeof v === 'bigint' ? v.toString() : v));
  } catch {
    return '"[unserialisable]"';
  }
}

/** Human-readable single-line records on a text stream: `LEVEL msg {"field":...}`. */
export class ConsoleLoggerSink implements LoggerSink {
  readonly #stream: TextStream;
  readonly #threshold: number;

  constructor(opts: ConsoleLoggerSinkOptions = {}) {
    this.#stream = opts.stream ?? process.stderr;
    this.#threshold = levelRank(opts.level ?? 'trace');
  }

  write(record: LogRecord): void {
    if (levelRank(record.level) < this.#threshold) return;
    const fields = Object.keys(record.fields).length === 0 ? '' : ` ${safeJson(record.fields)}`;
    // Messages are single-line by convention; escaping keeps one record per line regardless.
    const msg = record.msg.replace(/\r?\n/g, '\\n');
    this.#stream.write(`${record.level.toUpperCase().padEnd(5)} ${msg}${fields}\n`);
  }
}

/** The sonic-boom state fields `PinoLoggerSink` reads to know when output is flushed. */
interface SonicBoomState {
  readonly destroyed?: unknown;
  readonly fd?: unknown;
  readonly _writing?: unknown;
  readonly _len?: unknown;
  flushSync?: () => void;
}

/** Options of {@link PinoLoggerSink}. */
export interface PinoLoggerSinkOptions {
  /** Log file (parent directories are created); default: stderr. */
  readonly file?: string;
  readonly level: LogLevel;
}

/**
 * JSON lines through pino's asynchronous destination (sonic-boom), so `write` never blocks on
 * I/O. Records keep their fields at the top level; `t` carries the logger clock's time when set.
 * `flush()` waits for buffered output; `dispose()` flushes and closes a log file.
 *
 * Logging is best effort: when the destination fails (the file cannot be created, the disk is
 * full, the directory was deleted) the sink drops further records instead of buffering them in
 * memory, `flush()` / `dispose()` still resolve, and the host is not crashed by an `'error'`
 * event or by pino's exit-time flush.
 */
export class PinoLoggerSink implements LoggerSink {
  readonly #destination: ReturnType<typeof pino.destination>;
  readonly #logger: pino.Logger;
  readonly #ownsFile: boolean;
  #failed = false;
  #disposed: Promise<void> | undefined;

  constructor(opts: PinoLoggerSinkOptions) {
    this.#ownsFile = opts.file !== undefined;
    this.#destination = pino.destination({
      dest: opts.file ?? 2,
      sync: false,
      mkdir: true,
    });
    // Before pino's own EPIPE filter, so every failure is seen here.
    this.#destination.prependListener('error', () => {
      this.#fail();
    });
    this.#logger = pino(
      { level: opts.level, base: { pid: process.pid }, timestamp: pino.stdTimeFunctions.epochTime },
      this.#destination,
    );
  }

  write(record: LogRecord): void {
    if (this.#disposed !== undefined || this.#failed) return;
    const fields = record.time === undefined ? record.fields : { ...record.fields, t: record.time };
    this.#logger[record.level](fields, record.msg);
  }

  /** Resolves when buffered records reached the OS. Never rejects. */
  flush(): Promise<void> {
    if (this.#disposed !== undefined) return this.#disposed;
    return this.#flush();
  }

  /** Flushes and closes the destination (a log file; stderr stays open). Idempotent. */
  dispose(): Promise<void> {
    this.#disposed ??= this.#flush().then(
      () =>
        new Promise<void>((resolve) => {
          // A failed destination was already destroyed (or never opened): nothing to close.
          if (!this.#ownsFile || this.#failed) {
            resolve();
            return;
          }
          this.#destination.once('close', () => {
            resolve();
          });
          try {
            this.#destination.end();
          } catch {
            resolve();
          }
        }),
    );
    return this.#disposed;
  }

  /**
   * After a destination error sonic-boom keeps the unwritten bytes (`_len > 0`), never emits
   * `drain`, and with a file that never opened (`fd < 0`) `end()` / `destroy()` wait for a
   * `ready` that never comes while pino's exit hook calls `flushSync()` and throws. So the
   * destination is neutralised the way pino does for EPIPE: its synchronous flush becomes a
   * no-op, an open file is destroyed (closing the descriptor and unregistering the exit hook),
   * and the sink drops records from now on.
   */
  #fail(): void {
    if (this.#failed) return;
    this.#failed = true;
    const state = this.#destination as unknown as SonicBoomState; // sonic-boom internals
    state.flushSync = () => undefined;
    if (typeof state.fd === 'number' && state.fd >= 0 && state.destroyed !== true) {
      try {
        this.#destination.destroy();
      } catch {
        // Closing a broken destination is best effort.
      }
    }
  }

  /**
   * Waits until the destination has written everything handed to it. sonic-boom's own
   * `flush(cb)` calls back immediately for `minLength: 0` destinations (pino's default) even
   * while a write is in flight, so idleness is read from its state (`_writing`, `_len`; stable
   * across sonic-boom 3 and 4) and re-checked on every `drain` / `ready`.
   */
  async #flush(): Promise<void> {
    const d = this.#destination;
    for (;;) {
      const state = d as unknown as SonicBoomState; // sonic-boom internals, see above
      if (this.#failed || state.destroyed === true) return;
      if (state._writing !== true && state._len === 0) return;
      await new Promise<void>((resolve) => {
        const done = (): void => {
          d.off('drain', done);
          d.off('ready', done);
          d.off('close', done);
          d.off('error', done);
          resolve();
        };
        d.once('drain', done);
        d.once('ready', done);
        d.once('close', done);
        d.once('error', done);
      });
    }
  }
}
