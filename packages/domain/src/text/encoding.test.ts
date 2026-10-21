import { describe, expect, it } from 'vitest';

import { decodeText, detectEncoding, encodeText, sniffBinary } from './index.js';

const bytes = (...n: number[]): Uint8Array => Uint8Array.from(n);
const ascii = (s: string): Uint8Array => new TextEncoder().encode(s);

describe('detectEncoding', () => {
  it('detects the UTF-8 BOM', () => {
    expect(detectEncoding(bytes(0xef, 0xbb, 0xbf, 0x68, 0x69))).toEqual({
      encoding: 'utf-8',
      bom: true,
      confidence: 1,
    });
  });
  it('detects UTF-16LE and BE BOMs', () => {
    expect(detectEncoding(bytes(0xff, 0xfe, 0x68, 0x00))).toEqual({
      encoding: 'utf-16le',
      bom: true,
      confidence: 1,
    });
    expect(detectEncoding(bytes(0xfe, 0xff, 0x00, 0x68))).toEqual({
      encoding: 'utf-16be',
      bom: true,
      confidence: 1,
    });
  });
  it('treats a BOM-only buffer as that encoding', () => {
    expect(detectEncoding(bytes(0xff, 0xfe)).encoding).toBe('utf-16le');
    expect(detectEncoding(bytes(0xef, 0xbb, 0xbf)).encoding).toBe('utf-8');
  });
  it('detects BOM-less UTF-16 by zero-byte pattern', () => {
    const le = encodeText('hello world, this is text', 'utf-16le', false);
    const be = encodeText('hello world, this is text', 'utf-16be', false);
    expect(detectEncoding(le)).toMatchObject({ encoding: 'utf-16le', bom: false });
    expect(detectEncoding(be)).toMatchObject({ encoding: 'utf-16be', bom: false });
  });
  it('reports empty input as UTF-8 with full confidence', () => {
    expect(detectEncoding(new Uint8Array())).toEqual({
      encoding: 'utf-8',
      bom: false,
      confidence: 1,
    });
  });
  it('reports ASCII as UTF-8 with confidence 1 and non-ASCII UTF-8 slightly lower', () => {
    expect(detectEncoding(ascii('plain'))).toEqual({
      encoding: 'utf-8',
      bom: false,
      confidence: 1,
    });
    const r = detectEncoding(ascii('café ☕'));
    expect(r.encoding).toBe('utf-8');
    expect(r.confidence).toBeLessThan(1);
    expect(r.confidence).toBeGreaterThan(0.9);
  });
  it('falls back to latin1 for invalid UTF-8', () => {
    expect(detectEncoding(bytes(0x63, 0x61, 0x66, 0xe9))).toMatchObject({
      encoding: 'latin1',
      bom: false,
    });
  });
  it('detects binary by NUL bytes that do not form a UTF-16 pattern', () => {
    expect(
      detectEncoding(bytes(0x01, 0x00, 0x02, 0x03, 0x00, 0x00, 0x7f, 0x80, 0x00)).encoding,
    ).toBe('binary');
    expect(detectEncoding(bytes(0x00)).encoding).toBe('binary');
  });
  it('detects binary by a high share of control bytes', () => {
    expect(
      detectEncoding(Uint8Array.from({ length: 100 }, (_, i) => (i % 2 === 0 ? 1 : 2))).encoding,
    ).toBe('binary');
  });
  it('keeps tabs, newlines and escape sequences as text', () => {
    expect(detectEncoding(ascii('a\tb\r\n\u001b[0mc\n')).encoding).toBe('utf-8');
  });
  it('honours a latin1 hint for ambiguous bytes', () => {
    expect(detectEncoding(ascii('café'), 'latin1')).toMatchObject({
      encoding: 'latin1',
      confidence: 0.9,
    });
    expect(detectEncoding(ascii('café'), 'ISO-8859-1').encoding).toBe('latin1');
  });
  it('rejects a utf-8 hint when bytes are invalid and a UTF-16 hint when they do not decode', () => {
    expect(detectEncoding(bytes(0xe9, 0x41), 'utf-8').encoding).toBe('latin1');
    expect(detectEncoding(ascii('abc'), 'utf-16le').encoding).toBe('utf-8');
    expect(detectEncoding(bytes(0x41, 0x00, 0x00, 0xd8), 'utf-16le').encoding).not.toBe('utf-16le');
  });
  it('accepts a valid UTF-16 hint and ignores unknown or binary hints', () => {
    expect(detectEncoding(bytes(0x41, 0x42), 'UTF-16BE').encoding).toBe('utf-16be');
    expect(detectEncoding(ascii('abc'), 'klingon').encoding).toBe('utf-8');
    expect(detectEncoding(ascii('abc'), 'binary').encoding).toBe('utf-8');
    expect(detectEncoding(ascii('abc'), 'utf8').encoding).toBe('utf-8');
  });
  it('honours a UTF-16 hint when the zero-byte pattern is too weak to sniff, but not other hints', () => {
    const text = '日本語のテキスト abc 日本語 def\n';
    const le = encodeText(text, 'utf-16le', false);
    expect(detectEncoding(le).encoding).toBe('binary');
    expect(detectEncoding(le, 'utf-16le')).toEqual({
      encoding: 'utf-16le',
      bom: false,
      confidence: 0.9,
    });
    expect(decodeText(le, 'utf-16le')).toEqual({ text, lossy: false });
    expect(detectEncoding(encodeText(text, 'utf-16be', false), 'utf-16be').encoding).toBe(
      'utf-16be',
    );
    // Odd length cannot be UTF-16; NULs still mean binary for a latin1 or utf-8 hint.
    expect(detectEncoding(le.subarray(1), 'utf-16le').encoding).toBe('binary');
    expect(detectEncoding(bytes(0x61, 0x00, 0x62), 'latin1').encoding).toBe('binary');
    expect(detectEncoding(bytes(0x61, 0x00, 0x62), 'utf-8').encoding).toBe('binary');
  });
  it('lets a BOM win over the hint', () => {
    expect(detectEncoding(bytes(0xef, 0xbb, 0xbf, 0x61), 'latin1').encoding).toBe('utf-8');
  });
  it('works on subarray views with a byte offset', () => {
    const backing = bytes(9, 9, 0xff, 0xfe, 0x41, 0x00);
    expect(detectEncoding(backing.subarray(2)).encoding).toBe('utf-16le');
    expect(decodeText(backing.subarray(2), 'utf-16le').text).toBe('A');
  });
});

describe('decodeText', () => {
  it('decodes valid UTF-8 without lossy and strips the BOM', () => {
    expect(decodeText(bytes(0xef, 0xbb, 0xbf, 0xc3, 0xa9), 'utf-8')).toEqual({
      text: 'é',
      lossy: false,
    });
  });
  it('sets lossy for invalid UTF-8 and substitutes U+FFFD', () => {
    expect(decodeText(bytes(0x61, 0xff, 0x62), 'utf-8')).toEqual({ text: 'a�b', lossy: true });
    expect(decodeText(bytes(0xe2, 0x82), 'utf8')).toMatchObject({ lossy: true });
  });
  it('decodes UTF-16 with and without BOM in both byte orders', () => {
    expect(decodeText(bytes(0xff, 0xfe, 0x68, 0x00, 0x69, 0x00), 'utf-16le').text).toBe('hi');
    expect(decodeText(bytes(0x68, 0x00, 0x69, 0x00), 'utf-16le').text).toBe('hi');
    expect(decodeText(bytes(0xfe, 0xff, 0x00, 0x68, 0x00, 0x69), 'utf-16be').text).toBe('hi');
    expect(decodeText(bytes(0x00, 0x68, 0x00, 0x69), 'utf-16be')).toEqual({
      text: 'hi',
      lossy: false,
    });
  });
  it('decodes surrogate pairs', () => {
    expect(decodeText(bytes(0x3d, 0xd8, 0x00, 0xde), 'utf-16le')).toEqual({
      text: '😀',
      lossy: false,
    });
  });
  it('flags lone surrogates and odd lengths as lossy', () => {
    expect(decodeText(bytes(0x00, 0xd8, 0x41, 0x00), 'utf-16le')).toEqual({
      text: '�A',
      lossy: true,
    });
    expect(decodeText(bytes(0x00, 0xdc), 'utf-16le')).toEqual({ text: '�', lossy: true });
    expect(decodeText(bytes(0x00, 0xd8), 'utf-16le')).toEqual({ text: '�', lossy: true });
    expect(decodeText(bytes(0x41, 0x00, 0x42), 'utf-16le')).toEqual({ text: 'A�', lossy: true });
  });
  it('decodes latin1 and binary byte-for-byte', () => {
    expect(decodeText(bytes(0x63, 0xe9, 0xff), 'latin1')).toEqual({ text: 'céÿ', lossy: false });
    expect(decodeText(bytes(0x00, 0x80), 'binary')).toEqual({ text: '\u0000\u0080', lossy: false });
    expect(decodeText(bytes(0xe9), 'ISO-8859-1').text).toBe('é');
  });
  it('decodes unknown encodings as UTF-8 and marks them lossy', () => {
    expect(decodeText(ascii('abc'), 'ebcdic')).toEqual({ text: 'abc', lossy: true });
  });
  it('handles empty input and huge input', () => {
    expect(decodeText(new Uint8Array(), 'utf-16le')).toEqual({ text: '', lossy: false });
    const big = new Uint8Array(3_000_000).fill(0x61);
    expect(decodeText(big, 'latin1').text.length).toBe(3_000_000);
    expect(decodeText(big, 'utf-8').text.length).toBe(3_000_000);
    expect(decodeText(big.subarray(0, 2_000_000), 'utf-16le').text.length).toBe(1_000_000);
  });
});

describe('encodeText', () => {
  it('encodes UTF-8 with and without BOM', () => {
    expect([...encodeText('é', 'utf-8', false)]).toEqual([0xc3, 0xa9]);
    expect([...encodeText('é', 'utf-8', true)]).toEqual([0xef, 0xbb, 0xbf, 0xc3, 0xa9]);
  });
  it('encodes UTF-16 in both byte orders with optional BOM', () => {
    expect([...encodeText('A', 'utf-16le', true)]).toEqual([0xff, 0xfe, 0x41, 0x00]);
    expect([...encodeText('A', 'utf-16be', true)]).toEqual([0xfe, 0xff, 0x00, 0x41]);
    expect([...encodeText('A', 'utf-16le', false)]).toEqual([0x41, 0x00]);
    expect([...encodeText('😀', 'utf-16be', false)]).toEqual([0xd8, 0x3d, 0xde, 0x00]);
  });
  it('replaces lone surrogates in UTF-16', () => {
    expect([...encodeText('\ud800a', 'utf-16le', false)]).toEqual([0xfd, 0xff, 0x61, 0x00]);
    expect([...encodeText('\udc00', 'utf-16le', false)]).toEqual([0xfd, 0xff]);
  });
  it('encodes latin1, substituting ? for unrepresentable characters and never adding a BOM', () => {
    expect([...encodeText('é€😀', 'latin1', true)]).toEqual([0xe9, 0x3f, 0x3f]);
  });
  it('treats unknown encodings as UTF-8', () => {
    expect([...encodeText('a', 'nope', false)]).toEqual([0x61]);
  });
  it('handles empty text', () => {
    expect(encodeText('', 'utf-16le', false).length).toBe(0);
    expect(encodeText('', 'utf-8', true).length).toBe(3);
  });
  it('detect + decode roundtrips a BOM-marked file back to the same bytes', () => {
    const original = encodeText('héllo\r\nwörld', 'utf-16le', true);
    const d = detectEncoding(original);
    expect(encodeText(decodeText(original, d.encoding).text, d.encoding, d.bom)).toEqual(original);
  });
});

describe('sniffBinary', () => {
  it('flags NUL bytes', () => {
    expect(sniffBinary(bytes(0x61, 0x00, 0x62))).toBe(true);
  });
  it('does not flag text, empty input, or BOM-marked UTF-16', () => {
    expect(sniffBinary(ascii('hello\n'))).toBe(false);
    expect(sniffBinary(new Uint8Array())).toBe(false);
    expect(sniffBinary(encodeText('hi', 'utf-16le', true))).toBe(false);
    expect(sniffBinary(encodeText('hi', 'utf-16be', true))).toBe(false);
  });
  it('only inspects the first 8000 bytes', () => {
    const b = new Uint8Array(9000).fill(0x61);
    b[8500] = 0;
    expect(sniffBinary(b)).toBe(false);
    b[7999] = 0;
    expect(sniffBinary(b)).toBe(true);
  });
});
