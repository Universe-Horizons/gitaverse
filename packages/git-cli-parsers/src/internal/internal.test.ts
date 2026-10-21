import { describe, expect, it } from 'vitest';

import { bytes, utf8 } from '../__fixtures__/bytes.js';

import {
  DelimiterSplitter,
  EMPTY_BYTES,
  concatBytes,
  decodeHexInto,
  hexValue,
  parseDecimal,
  splitBytes,
  startsWithAscii,
} from './bytes.js';
import { parseError, parseFail } from './errors.js';
import { FixedRecordReader } from './log-records.js';
import { makeSignature, parseIsoOffset, parseRawDate, parseUnixSeconds } from './signature.js';
import { decodeUtf8, decodeUtf8Checked, encodeUtf8, isValidUtf8 } from './utf8.js';
import { oidListValue, oidValue, refNameValue, relPathValue, repoPathValue } from './values.js';

const dec = new TextDecoder();

describe('concatBytes', () => {
  it('concatenates in order, including empty parts', () => {
    expect(Array.from(concatBytes([utf8('ab'), EMPTY_BYTES, utf8('c')]))).toEqual([97, 98, 99]);
    expect(concatBytes([]).length).toBe(0);
  });
});

describe('DelimiterSplitter', () => {
  function collect(chunks: readonly Uint8Array[]): { tokens: string[]; rest: string } {
    const s = new DelimiterSplitter(0x00);
    const tokens: string[] = [];
    for (const c of chunks) {
      s.push(c, (t) => {
        tokens.push(dec.decode(t));
        return true;
      });
    }
    return { tokens, rest: dec.decode(s.rest()) };
  }

  it('splits one chunk and keeps the unterminated tail', () => {
    expect(collect([bytes('a', [0], 'bc', [0], 'tail')])).toEqual({
      tokens: ['a', 'bc'],
      rest: 'tail',
    });
  });

  it('joins tokens split across many chunks', () => {
    expect(collect([utf8('ab'), utf8('c'), bytes([0], 'd'), bytes('e', [0])])).toEqual({
      tokens: ['abc', 'de'],
      rest: '',
    });
  });

  it('reports empty tokens between adjacent delimiters', () => {
    expect(collect([bytes([0, 0], 'x', [0])]).tokens).toEqual(['', '', 'x']);
  });

  it('tracks pending bytes and clears them with rest()', () => {
    const s = new DelimiterSplitter(0x0a);
    s.push(utf8('abc'), () => true);
    s.push(utf8('de'), () => true);
    expect(s.pendingLength).toBe(5);
    expect(dec.decode(s.rest())).toBe('abcde');
    expect(s.pendingLength).toBe(0);
    expect(s.rest().length).toBe(0);
  });

  it('copies the tail so the caller may reuse its chunk buffer', () => {
    const s = new DelimiterSplitter(0x0a);
    const buf = utf8('xy');
    s.push(buf, () => true);
    buf.fill(0x41);
    expect(dec.decode(s.rest())).toBe('xy');
  });

  it('stops at the callback returning false and drops the rest of the chunk', () => {
    const s = new DelimiterSplitter(0x0a);
    const seen: string[] = [];
    s.push(utf8('a\nb\nc'), (t) => {
      seen.push(dec.decode(t));
      return false;
    });
    expect(seen).toEqual(['a']);
    expect(s.pendingLength).toBe(0);
  });
});

describe('splitBytes', () => {
  it('does not emit an empty token for a trailing delimiter', () => {
    expect(splitBytes(utf8('a\nb\n'), 0x0a).map((t) => dec.decode(t))).toEqual(['a', 'b']);
    expect(splitBytes(utf8('a\nb'), 0x0a).map((t) => dec.decode(t))).toEqual(['a', 'b']);
    expect(splitBytes(EMPTY_BYTES, 0x0a)).toEqual([]);
    expect(splitBytes(utf8('\n\n'), 0x0a).map((t) => t.length)).toEqual([0, 0]);
  });
});

describe('startsWithAscii', () => {
  it('matches at an offset and rejects short input', () => {
    expect(startsWithAscii(utf8('diff --git'), 'diff')).toBe(true);
    expect(startsWithAscii(utf8('xdiff'), 'diff', 1)).toBe(true);
    expect(startsWithAscii(utf8('dif'), 'diff')).toBe(false);
    expect(startsWithAscii(utf8('diFf'), 'diff')).toBe(false);
  });
});

describe('parseDecimal', () => {
  it('parses digit runs and rejects anything else', () => {
    expect(parseDecimal(utf8('0'))).toBe(0);
    expect(parseDecimal(utf8('1700000000'))).toBe(1700000000);
    expect(parseDecimal(utf8('x12y'), 1, 3)).toBe(12);
    expect(parseDecimal(utf8(''))).toBe(-1);
    expect(parseDecimal(utf8('-1'))).toBe(-1);
    expect(parseDecimal(utf8('1a'))).toBe(-1);
    expect(parseDecimal(utf8('1/'))).toBe(-1);
    expect(parseDecimal(utf8(':'))).toBe(-1);
    expect(parseDecimal(utf8('9'.repeat(16)))).toBe(-1);
    expect(parseDecimal(utf8('9'.repeat(15)))).toBe(999999999999999);
  });
});

describe('hexValue / decodeHexInto', () => {
  it('maps hex digits of both cases', () => {
    expect(['0', '9', 'a', 'f', 'A', 'F'].map((c) => hexValue(c.charCodeAt(0)))).toEqual([
      0, 9, 10, 15, 10, 15,
    ]);
    expect(['g', 'G', '/', ':', '@', '`'].map((c) => hexValue(c.charCodeAt(0)))).toEqual([
      -1, -1, -1, -1, -1, -1,
    ]);
  });

  it('decodes into the target offset and fails on a non-hex digit', () => {
    const out = new Uint8Array(4);
    expect(decodeHexInto(utf8('xx0aFf'), 2, 2, out, 1)).toBe(true);
    expect(Array.from(out)).toEqual([0, 0x0a, 0xff, 0]);
    expect(decodeHexInto(utf8('0g'), 0, 1, out, 0)).toBe(false);
    expect(decodeHexInto(utf8('g0'), 0, 1, out, 0)).toBe(false);
    expect(decodeHexInto(utf8('0'), 0, 1, out, 0)).toBe(false);
  });
});

describe('utf8', () => {
  it('decodes ASCII on the fast path and non-ASCII through TextDecoder', () => {
    expect(decodeUtf8(EMPTY_BYTES)).toBe('');
    expect(decodeUtf8(utf8('plain'))).toBe('plain');
    expect(decodeUtf8(utf8('café 😀'))).toBe('café 😀');
    const long = 'x'.repeat(1000);
    expect(decodeUtf8(utf8(long))).toBe(long);
  });

  it('keeps a leading BOM and replaces invalid bytes', () => {
    expect(decodeUtf8(Uint8Array.from([0xef, 0xbb, 0xbf, 0x41]))).toBe('\ufeffA');
    expect(decodeUtf8Checked(Uint8Array.from([0x41, 0xff]))).toEqual({
      text: 'A\ufffd',
      lossy: true,
    });
    expect(decodeUtf8Checked(utf8('ok é'))).toEqual({ text: 'ok é', lossy: false });
  });

  it.each([
    [[0xc2, 0xa9], true],
    [[0xe2, 0x82, 0xac], true],
    [[0xf0, 0x9f, 0x98, 0x80], true],
    [[0xc0, 0x80], false], // overlong
    [[0xc1, 0xbf], false], // overlong
    [[0xe0, 0x80, 0x80], false], // overlong 3-byte
    [[0xed, 0xa0, 0x80], false], // surrogate
    [[0xf0, 0x80, 0x80, 0x80], false], // overlong 4-byte
    [[0xf4, 0x90, 0x80, 0x80], false], // above U+10FFFF
    [[0xf5, 0x80, 0x80, 0x80], false],
    [[0x80], false], // lone continuation
    [[0xc2], false], // truncated
    [[0xe2, 0x82], false],
    [[0xe2, 0x41, 0x41], false], // bad continuation
    [[0xf0, 0x9f, 0x98, 0x41], false],
  ])('isValidUtf8(%j) === %s', (input, valid) => {
    expect(isValidUtf8(Uint8Array.from(input))).toBe(valid);
  });

  it('encodes lone surrogates as U+FFFD', () => {
    expect(Array.from(encodeUtf8('\ud800'))).toEqual([0xef, 0xbf, 0xbd]);
  });
});

describe('parseError', () => {
  it('builds a ParseError with parser, reason, record and a truncated excerpt', () => {
    const e = parseError('p', 'bad thing', { record: 3, near: utf8('x'.repeat(200)) });
    expect(e.code).toBe('ParseError');
    expect(e.retryable).toBe(false);
    expect(e.message.params).toEqual({ parser: 'p', reason: 'bad thing' });
    const details = e.details as Record<string, unknown>;
    expect(details['record']).toBe(3);
    expect(String(details['near']).length).toBeLessThanOrEqual(80);
  });

  it('truncates a long string excerpt with an ellipsis and omits absent context', () => {
    const e = parseError('p', 'r', { near: 'y'.repeat(100) });
    const details = e.details as Record<string, unknown>;
    expect(details['near']).toBe(`${'y'.repeat(80)}...`);
    expect(details['record']).toBeUndefined();
    const bare = parseError('p', 'r').details as Record<string, unknown>;
    expect(bare).toEqual({ parser: 'p', reason: 'r' });
  });

  it('parseFail wraps it in Err', () => {
    const r = parseFail('p', 'r');
    expect(r.ok).toBe(false);
    expect(r.error.code).toBe('ParseError');
  });
});

describe('signature helpers', () => {
  it('parses Unix seconds', () => {
    expect(parseUnixSeconds('0')).toBe(0);
    expect(parseUnixSeconds('1700000000')).toBe(1700000000);
    expect(parseUnixSeconds('')).toBeUndefined();
    expect(parseUnixSeconds('-1')).toBeUndefined();
    expect(parseUnixSeconds('1.5')).toBeUndefined();
  });

  it('reads the offset of strict ISO dates', () => {
    expect(parseIsoOffset('2024-01-02T03:04:05+01:30')).toBe(90);
    expect(parseIsoOffset('2024-01-02T03:04:05-05:00')).toBe(-300);
    expect(parseIsoOffset('2024-01-02T03:04:05+0130')).toBe(90);
    expect(parseIsoOffset('2024-01-02T03:04:05Z')).toBe(0);
    expect(parseIsoOffset('2024-01-02T03:04:05')).toBeUndefined();
    expect(parseIsoOffset('')).toBeUndefined();
  });

  it('parses raw dates', () => {
    expect(parseRawDate('1700000000 +0130')).toEqual({ time: 1700000000, offsetMinutes: 90 });
    expect(parseRawDate('5 -1200')).toEqual({ time: 5, offsetMinutes: -720 });
    expect(parseRawDate('1700000000')).toBeUndefined();
    expect(parseRawDate('x +0000')).toBeUndefined();
  });

  it('makeSignature combines the parts or returns undefined', () => {
    expect(makeSignature('A', 'a@x', '10', '1970-01-01T00:00:10-02:00')).toEqual({
      name: 'A',
      email: 'a@x',
      time: 10,
      offsetMinutes: -120,
    });
    expect(makeSignature('A', 'a@x', 'x', '1970-01-01T00:00:10Z')).toBeUndefined();
    expect(makeSignature('A', 'a@x', '10', 'garbage')).toBeUndefined();
  });
});

describe('value converters', () => {
  it('oidValue accepts sha1/sha256 and reports invalid ids as ParseError', () => {
    expect(oidValue('p', 'a'.repeat(40)).ok).toBe(true);
    expect(oidValue('p', 'b'.repeat(64)).ok).toBe(true);
    const bad = oidValue('p', 'xyz', 2);
    expect(!bad.ok && bad.error.code).toBe('ParseError');
    expect(!bad.ok && (bad.error.details as Record<string, unknown>)['record']).toBe(2);
    const noRecord = oidValue('p', 'xyz');
    expect(!noRecord.ok && (noRecord.error.details as Record<string, unknown>)['record']).toBe(
      undefined,
    );
  });

  it('oidListValue splits on spaces; empty text is an empty list', () => {
    expect(oidListValue('p', '')).toEqual({ ok: true, value: [] });
    const two = oidListValue('p', `${'a'.repeat(40)} ${'b'.repeat(40)}`);
    expect(two.ok && two.value.length).toBe(2);
    expect(oidListValue('p', `${'a'.repeat(40)} nope`).ok).toBe(false);
  });

  it('refNameValue, relPathValue and repoPathValue map domain failures to ParseError', () => {
    expect(refNameValue('p', 'refs/heads/main').ok).toBe(true);
    for (const r of [
      refNameValue('p', 'refs/heads/a..b', 1),
      refNameValue('p', 'bad..name'),
      relPathValue('p', '../escape', 1),
      relPathValue('p', ''),
      repoPathValue('p', 'relative/path', 1),
      repoPathValue('p', 'relative'),
    ]) {
      expect(r.ok).toBe(false);
      expect(!r.ok && r.error.code).toBe('ParseError');
    }
    expect(relPathValue('p', 'dir/file name.txt').ok).toBe(true);
    expect(repoPathValue('p', 'C:\\repo').ok).toBe(true);
  });
});

describe('FixedRecordReader', () => {
  const RS = '\x1e';

  function run(input: Uint8Array, count = 2): { records: string[][]; error?: string } {
    const reader = new FixedRecordReader('test', count);
    const records: string[][] = [];
    const e1 = reader.push(input, (fields) => {
      records.push(fields.map((f) => dec.decode(f)));
      return undefined;
    });
    const e2 = e1 ?? reader.end();
    return e2 === undefined
      ? { records }
      : { records, error: String((e2.details as Record<string, unknown>)['reason']) };
  }

  it('reads sentinel-framed records', () => {
    expect(run(bytes(RS, 'a', [0], 'b', [0], RS, 'c', [0], 'd', [0]))).toEqual({
      records: [
        ['a', 'b'],
        ['c', 'd'],
      ],
    });
  });

  it('detects a missing sentinel (field count too high) at the next record', () => {
    const r = run(bytes(RS, 'a', [0], 'b', [0], 'extra', [0], RS, 'c', [0], 'd', [0]));
    expect(r.records).toEqual([['a', 'b']]);
    expect(r.error).toMatch(/RS sentinel/);
  });

  it('detects a record cut short at end of input', () => {
    expect(run(bytes(RS, 'a', [0])).error).toMatch(/ends inside a record/);
    expect(run(bytes(RS, 'a', [0], 'b')).error).toMatch(/ends inside a record/);
  });

  it('stops at the first callback error', () => {
    const reader = new FixedRecordReader('test', 1);
    let calls = 0;
    const e = reader.push(bytes(RS, 'a', [0], RS, 'b', [0]), () => {
      calls++;
      return parseError('test', 'stop');
    });
    expect(calls).toBe(1);
    expect(e?.code).toBe('ParseError');
    expect(reader.records).toBe(1);
  });
});
