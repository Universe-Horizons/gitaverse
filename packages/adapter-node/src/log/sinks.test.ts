import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { createLogger, type LogRecord } from '@git-averse/kernel';

import { ConsoleLoggerSink, RingBufferSink } from './sinks.js';

const rec = (msg: string, level: LogRecord['level'] = 'info'): LogRecord => ({
  level,
  msg,
  fields: {},
});

describe('RingBufferSink', () => {
  it('keeps records oldest first while below capacity', () => {
    const sink = new RingBufferSink(3);
    expect(sink.snapshot()).toEqual([]);
    sink.write(rec('a'));
    sink.write(rec('b'));
    expect(sink.snapshot().map((r) => r.msg)).toEqual(['a', 'b']);
  });

  it('drops the oldest records beyond capacity', () => {
    const sink = new RingBufferSink(3);
    for (const m of ['a', 'b', 'c', 'd', 'e']) sink.write(rec(m));
    expect(sink.snapshot().map((r) => r.msg)).toEqual(['c', 'd', 'e']);
  });

  it('capacity 1 keeps only the last record; clear empties', () => {
    const sink = new RingBufferSink(1);
    sink.write(rec('a'));
    sink.write(rec('b'));
    expect(sink.snapshot().map((r) => r.msg)).toEqual(['b']);
    sink.clear();
    expect(sink.snapshot()).toEqual([]);
    sink.write(rec('c'));
    expect(sink.snapshot().map((r) => r.msg)).toEqual(['c']);
  });

  it('snapshot is a copy', () => {
    const sink = new RingBufferSink(2);
    sink.write(rec('a'));
    const snap = sink.snapshot();
    sink.write(rec('b'));
    expect(snap.map((r) => r.msg)).toEqual(['a']);
  });

  it('rejects non-positive or fractional capacities', () => {
    for (const bad of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY]) {
      expect(() => new RingBufferSink(bad)).toThrow();
    }
  });

  it('property: snapshot equals the last min(n, capacity) writes in order', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: 1, max: 20 }),
        fc.array(fc.string(), { maxLength: 60 }),
        (cap, msgs) => {
          const sink = new RingBufferSink(cap);
          for (const m of msgs) sink.write(rec(m));
          expect(sink.snapshot().map((r) => r.msg)).toEqual(
            msgs.slice(Math.max(0, msgs.length - cap)),
          );
        },
      ),
    );
  });

  it('works as a kernel logger sink (records arrive redacted)', () => {
    const sink = new RingBufferSink(10);
    const logger = createLogger([sink], 'debug').child({ repoId: 'r1' });
    logger.trace('dropped');
    logger.info('fetch https://user:hunter2@example.com/x', { n: 1 });
    const [only] = sink.snapshot();
    expect(sink.snapshot()).toHaveLength(1);
    expect(only?.msg).not.toContain('hunter2');
    expect(only?.fields).toEqual({ repoId: 'r1', n: 1 });
  });
});

describe('ConsoleLoggerSink', () => {
  function capture(): { readonly lines: string[]; readonly stream: { write(s: string): void } } {
    const lines: string[] = [];
    return { lines, stream: { write: (s) => lines.push(s) } };
  }

  it('writes one line per record with level, message and JSON fields', () => {
    const { lines, stream } = capture();
    const sink = new ConsoleLoggerSink({ stream });
    sink.write({ level: 'warn', msg: 'disk almost full', fields: { free: 12, path: '/x y' } });
    sink.write(rec('plain', 'error'));
    expect(lines).toEqual(['WARN  disk almost full {"free":12,"path":"/x y"}\n', 'ERROR plain\n']);
  });

  it('escapes line breaks so a record stays on one line', () => {
    const { lines, stream } = capture();
    new ConsoleLoggerSink({ stream }).write(rec('a\nb\r\nc'));
    expect(lines).toEqual(['INFO  a\\nb\\nc\n']);
  });

  it('filters by level', () => {
    const { lines, stream } = capture();
    const sink = new ConsoleLoggerSink({ stream, level: 'warn' });
    sink.write(rec('no', 'info'));
    sink.write(rec('yes', 'warn'));
    const silent = new ConsoleLoggerSink({ stream, level: 'silent' });
    silent.write(rec('never', 'error'));
    expect(lines).toEqual(['WARN  yes\n']);
  });

  it('survives fields JSON cannot serialise', () => {
    const { lines, stream } = capture();
    const cyclic: Record<string, unknown> = {};
    cyclic['self'] = cyclic;
    const sink = new ConsoleLoggerSink({ stream });
    sink.write({ level: 'info', msg: 'c', fields: { cyclic } });
    sink.write({ level: 'info', msg: 'b', fields: { big: 10n } });
    expect(lines).toEqual(['INFO  c "[unserialisable]"\n', 'INFO  b {"big":"10"}\n']);
  });

  it('defaults to stderr', () => {
    const original = process.stderr.write.bind(process.stderr);
    const seen: string[] = [];
    process.stderr.write = (s: string) => {
      seen.push(s);
      return true;
    }; // test stub
    try {
      new ConsoleLoggerSink().write(rec('to stderr'));
    } finally {
      process.stderr.write = original;
    }
    expect(seen).toEqual(['INFO  to stderr\n']);
  });
});
