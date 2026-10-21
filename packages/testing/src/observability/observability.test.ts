import { describe, expect, it } from 'vitest';

import { REDACTED, secret } from '@git-averse/kernel';

import { FakeMetrics } from './fake-metrics.js';
import { RecordingLogger } from './recording-logger.js';

describe('RecordingLogger', () => {
  it('records every level with fields, in order', () => {
    const log = new RecordingLogger();
    log.trace('t');
    log.debug('d', { a: 1 });
    log.info('i');
    log.warn('w');
    log.error('e', { code: 'Io' });
    expect(log.records.map((r) => r.level)).toEqual(['trace', 'debug', 'info', 'warn', 'error']);
    expect(log.records[1]?.fields).toEqual({ a: 1 });
    expect(log.messages()).toEqual(['t', 'd', 'i', 'w', 'e']);
    expect(log.messages('error')).toEqual(['e']);
  });

  it('honours a minimum level', () => {
    const log = new RecordingLogger({ level: 'warn' });
    log.info('dropped');
    log.warn('kept');
    expect(log.messages()).toEqual(['kept']);
  });

  it('children write into the parent with merged bindings', () => {
    const log = new RecordingLogger();
    const child = log.child({ repo: 'r1' }).child({ op: 'commit' });
    child.info('done', { op: 'override' });
    expect(log.records).toHaveLength(1);
    expect(log.records[0]?.fields).toEqual({ repo: 'r1', op: 'override' });
  });

  it('redacts secrets exactly like production', () => {
    const log = new RecordingLogger();
    const token = secret('ghp_supersecret');
    log.info('auth', { token });
    expect(JSON.stringify(log.records)).not.toContain('ghp_supersecret');
    expect(log.records[0]?.fields['token']).toBe(REDACTED);
  });

  it('find and clear', () => {
    const log = new RecordingLogger();
    log.info('spawn git status');
    log.info('spawn git log');
    log.info('other');
    expect(log.find('other')).toHaveLength(1);
    expect(log.find(/^spawn /)).toHaveLength(2);
    log.clear();
    expect(log.records).toEqual([]);
  });
});

describe('FakeMetrics', () => {
  it('sums counters per name and tags (tag order irrelevant)', () => {
    const m = new FakeMetrics();
    m.counter('spawn', { cmd: 'status', ok: 'y' }).inc();
    m.counter('spawn', { ok: 'y', cmd: 'status' }).inc(2);
    m.counter('spawn', { cmd: 'log', ok: 'y' }).inc();
    m.counter('other').inc();
    expect(m.counterValue('spawn')).toBe(4);
    expect(m.counterValue('spawn', { cmd: 'status' })).toBe(3);
    expect(m.counterValue('spawn', { ok: 'y' })).toBe(4);
    expect(m.counterValue('spawn', { cmd: 'gc' })).toBe(0);
    expect(m.counterValue('missing')).toBe(0);
  });

  it('keeps histogram observations', () => {
    const m = new FakeMetrics();
    const h = m.histogram('latency', { op: 'diff' });
    h.observe(1.5);
    h.observe(3);
    m.histogram('latency', { op: 'blob' }).observe(9);
    expect(m.histogramValues('latency', { op: 'diff' })).toEqual([1.5, 3]);
    expect(m.histogramValues('latency')).toEqual([1.5, 3, 9]);
  });

  it('lists names and resets values while instruments keep working', () => {
    const m = new FakeMetrics();
    const c = m.counter('b');
    c.inc();
    m.histogram('a').observe(1);
    expect(m.names).toEqual(['a', 'b']);
    m.reset();
    expect(m.counterValue('b')).toBe(0);
    expect(m.histogramValues('a')).toEqual([]);
    c.inc(5);
    expect(m.counterValue('b')).toBe(5);
  });
});
