import { describe, expect, it } from 'vitest';

import { bytes, utf8 } from '../__fixtures__/bytes.js';

import { cquotePath, quotedLength, unquoteCPath } from './c-quote.js';
import { Utf8StreamDecoder } from './utf8-stream-decoder.js';

describe('unquoteCPath', () => {
  it('returns unquoted input as raw UTF-8', () => {
    expect(unquoteCPath(utf8('dir/file name.txt'))).toEqual({
      path: 'dir/file name.txt',
      lossy: false,
    });
    expect(unquoteCPath(utf8('café'))).toEqual({ path: 'café', lossy: false });
    expect(unquoteCPath(new Uint8Array(0))).toEqual({ path: '', lossy: false });
    // A single quote character is not a quoted string.
    expect(unquoteCPath(utf8('"'))).toEqual({ path: '"', lossy: false });
    expect(unquoteCPath(utf8('"abc'))).toEqual({ path: '"abc', lossy: false });
  });

  it('decodes letter escapes', () => {
    expect(unquoteCPath(utf8('"a\\tb\\nc\\"d\\\\e\\a\\b\\v\\f\\r"')).path).toBe(
      'a\tb\nc"d\\e\x07\x08\x0b\x0c\r',
    );
  });

  it('decodes octal escapes into UTF-8 byte sequences', () => {
    expect(unquoteCPath(utf8('"caf\\303\\251.txt"'))).toEqual({ path: 'café.txt', lossy: false });
    expect(unquoteCPath(utf8('"\\360\\237\\230\\200"'))).toEqual({ path: '😀', lossy: false });
    expect(unquoteCPath(utf8('"\\001x"')).path).toBe('\x01x');
  });

  it('flags invalid UTF-8 bytes as lossy', () => {
    expect(unquoteCPath(utf8('"bad\\377"'))).toEqual({ path: 'bad\ufffd', lossy: true });
    expect(unquoteCPath(bytes('raw', [0xff]))).toEqual({ path: 'raw\ufffd', lossy: true });
  });

  it('keeps malformed escapes verbatim and flags them', () => {
    expect(unquoteCPath(utf8('"a\\qb"'))).toEqual({ path: 'a\\qb', lossy: true });
    // A backslash right before the closing quote has no payload inside the quotes.
    expect(unquoteCPath(utf8('"a\\"'))).toEqual({ path: 'a\\', lossy: true });
    // Octal above 0xff.
    expect(unquoteCPath(utf8('"\\777"'))).toEqual({ path: '\\777', lossy: true });
    // Too few octal digits: not an octal escape, unknown letter.
    expect(unquoteCPath(utf8('"\\12"'))).toEqual({ path: '\\12', lossy: true });
    // An unescaped quote inside the quotes.
    expect(unquoteCPath(utf8('"a"b"'))).toEqual({ path: 'a"b', lossy: true });
  });

  it('decodes an empty quoted string', () => {
    expect(unquoteCPath(utf8('""'))).toEqual({ path: '', lossy: false });
  });
});

describe('cquotePath', () => {
  it('leaves plain and non-ASCII names unchanged (core.quotepath=false)', () => {
    expect(cquotePath('dir/file name.txt')).toBe('dir/file name.txt');
    expect(cquotePath('日本語/ファイル.md')).toBe('日本語/ファイル.md');
    expect(cquotePath("it's #1")).toBe("it's #1");
  });

  it('quotes control characters, quotes and backslashes like git', () => {
    expect(cquotePath('a\tb')).toBe('"a\\tb"');
    expect(cquotePath('line\nbreak')).toBe('"line\\nbreak"');
    expect(cquotePath('say "hi"')).toBe('"say \\"hi\\""');
    expect(cquotePath('back\\slash')).toBe('"back\\\\slash"');
    expect(cquotePath('\x01\x7f')).toBe('"\\001\\177"');
    expect(cquotePath('\x07\x08\x0b\x0c\r')).toBe('"\\a\\b\\v\\f\\r"');
    expect(cquotePath('é\tü')).toBe('"é\\tü"');
  });

  it('round-trips through unquoteCPath', () => {
    for (const p of ['a\tb', 'x"y', 'q\\', 'é\n😀', '\x1f', 'plain']) {
      expect(unquoteCPath(utf8(cquotePath(p)))).toEqual({ path: p, lossy: false });
    }
  });
});

describe('quotedLength', () => {
  it('measures a leading quoted token including escapes', () => {
    expect(quotedLength(utf8('"a b" rest'))).toBe(5);
    expect(quotedLength(utf8('"a\\"b" rest'))).toBe(6);
    expect(quotedLength(utf8('"unterminated'))).toBe(-1);
    expect(quotedLength(utf8('plain'))).toBe(-1);
    expect(quotedLength(new Uint8Array(0))).toBe(-1);
  });
});

describe('Utf8StreamDecoder', () => {
  it('holds back a multi-byte sequence split across chunks', () => {
    const d = new Utf8StreamDecoder();
    const euro = utf8('€');
    expect(d.decode(euro.subarray(0, 1))).toBe('');
    expect(d.decode(euro.subarray(1, 2))).toBe('');
    expect(d.decode(euro.subarray(2))).toBe('€');
    expect(d.decode(new Uint8Array(0), true)).toBe('');
  });

  it('flushes an incomplete sequence as U+FFFD on final and can be reused', () => {
    const d = new Utf8StreamDecoder();
    expect(d.decode(Uint8Array.from([0xe2, 0x82]))).toBe('');
    expect(d.decode(new Uint8Array(0), true)).toBe('\ufffd');
    expect(d.decode(utf8('ok'), true)).toBe('ok');
  });

  it('keeps a leading BOM', () => {
    const d = new Utf8StreamDecoder();
    expect(d.decode(Uint8Array.from([0xef, 0xbb]))).toBe('');
    expect(d.decode(Uint8Array.from([0xbf, 0x41]), true)).toBe('\ufeffA');
  });
});
