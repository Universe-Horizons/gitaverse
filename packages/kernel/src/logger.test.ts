import { describe, expect, it } from 'vitest';

import { createLogger, logLevels, type LogRecord, type LoggerSink } from './logger.js';
import { REDACTED, secret } from './secret.js';

class MemorySink implements LoggerSink {
  readonly records: LogRecord[] = [];
  write(record: LogRecord): void {
    this.records.push(record);
  }
}

describe('createLogger', () => {
  it('writes records at or above the level to every sink', () => {
    const a = new MemorySink();
    const b = new MemorySink();
    const log = createLogger([a, b], 'info');
    log.trace('t');
    log.debug('d');
    log.info('i');
    log.warn('w', { n: 1 });
    log.error('e');
    expect(a.records.map((r) => r.level)).toEqual(['info', 'warn', 'error']);
    expect(b.records).toEqual(a.records);
    expect(a.records[1]).toEqual({ level: 'warn', msg: 'w', fields: { n: 1 } });
  });

  it('trace level writes everything; silent writes nothing', () => {
    const sink = new MemorySink();
    const all = createLogger([sink], 'trace');
    for (const level of logLevels) all[level](level);
    expect(sink.records.map((r) => r.msg)).toEqual([...logLevels]);
    const quiet = new MemorySink();
    const none = createLogger([quiet], 'silent');
    for (const level of logLevels) none[level](level);
    expect(quiet.records).toEqual([]);
  });

  it('works with no sinks', () => {
    expect(() => {
      createLogger([], 'trace').error('x');
    }).not.toThrow();
  });

  it('child loggers merge bindings; call fields win', () => {
    const sink = new MemorySink();
    const log = createLogger([sink], 'debug')
      .child({ repoId: 'r1', a: 1 })
      .child({ correlationId: 'c9', a: 2 });
    log.debug('x', { a: 3, b: true });
    log.info('y');
    expect(sink.records[0]?.fields).toEqual({ repoId: 'r1', correlationId: 'c9', a: 3, b: true });
    expect(sink.records[1]?.fields).toEqual({ repoId: 'r1', correlationId: 'c9', a: 2 });
  });

  it('stamps time from the clock when given', () => {
    const sink = new MemorySink();
    let t = 1000;
    const log = createLogger([sink], 'info', { clock: { now: () => t++ } });
    log.info('a');
    log.info('b');
    expect(sink.records.map((r) => r.time)).toEqual([1000, 1001]);
  });

  it('redacts message and fields', () => {
    const sink = new MemorySink();
    const token = secret('logger-secret-123');
    createLogger([sink], 'info').info(`push https://u:p@h/ with ${token}`, {
      password: 'x',
      header: `Authorization: Bearer ${token}`,
    });
    expect(sink.records[0]).toEqual({
      level: 'info',
      msg: `push https://${REDACTED}@h/ with ${REDACTED}`,
      fields: { password: REDACTED, header: `Authorization: Bearer ${REDACTED}` },
    });
  });

  it('a throwing sink does not starve the others; the error is rethrown', () => {
    const good = new MemorySink();
    const bad: LoggerSink = {
      write: () => {
        throw new Error('disk full');
      },
    };
    const log = createLogger([bad, good, bad], 'info');
    expect(() => {
      log.info('x');
    }).toThrow('disk full');
    expect(good.records).toHaveLength(1);
  });

  it('copies the sink list', () => {
    const sinks: LoggerSink[] = [];
    const log = createLogger(sinks, 'info');
    const late = new MemorySink();
    sinks.push(late);
    log.info('x');
    expect(late.records).toEqual([]);
  });
});

describe('createLogger sink errors', () => {
  it('rethrows the first sink error object', () => {
    const first = new Error('first');
    const sinks: LoggerSink[] = [
      {
        write: () => {
          throw first;
        },
      },
      {
        write: () => {
          throw new Error('second');
        },
      },
    ];
    try {
      createLogger(sinks, 'info').warn('x');
      expect.unreachable();
    } catch (e: unknown) {
      expect(e).toBe(first);
    }
  });

  it('records without fields carry only the bindings object', () => {
    const sink = new MemorySink();
    createLogger([sink], 'info').info('plain');
    expect(sink.records[0]?.fields).toEqual({});
  });
});
