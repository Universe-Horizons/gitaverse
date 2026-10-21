import { describe, expect, it } from 'vitest';

import { createLogger, type LogRecord } from '@git-averse/kernel';

import { LogEventSink } from './log-events.js';

describe('LogEventSink', () => {
  it('forwards records at or above its level', () => {
    const sink = new LogEventSink('warn');
    const got: LogRecord[] = [];
    const sub = sink.on((r) => got.push(r));
    const logger = createLogger([sink], 'trace');
    logger.info('quiet');
    logger.warn('loud', { a: 1 });
    logger.error('louder');
    sub.release();
    logger.error('after release');
    expect(got.map((r) => r.msg)).toEqual(['loud', 'louder']);
  });

  it('does not republish records logged by its own listeners', () => {
    const sink = new LogEventSink();
    const logger = createLogger([sink], 'trace');
    const got: string[] = [];
    sink.on((r) => {
      got.push(r.msg);
      logger.warn('logged from a listener');
    });
    logger.info('first');
    expect(got).toEqual(['first']);
  });

  it('defaults to info and ignores silent', () => {
    const sink = new LogEventSink();
    const got: string[] = [];
    sink.on((r) => got.push(r.msg));
    sink.write({ level: 'debug', msg: 'd', fields: {} });
    sink.write({ level: 'info', msg: 'i', fields: {} });
    expect(got).toEqual(['i']);
    const silent = new LogEventSink('silent');
    silent.on((r) => got.push(r.msg));
    silent.write({ level: 'error', msg: 'e', fields: {} });
    expect(got).toEqual(['i']);
  });
});
