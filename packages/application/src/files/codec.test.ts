/** Decoding on read and verified encoding on write: encodings, BOMs, EOL styles, edge inputs. */
import { describe, expect, it } from 'vitest';

import { decodeFile, encodeContent } from './codec.js';

const bytes = (...n: number[]): Uint8Array => Uint8Array.from(n);
const text = (s: string): Uint8Array => new TextEncoder().encode(s);

describe('decodeFile', () => {
  it('reads UTF-8 with LF endings', () => {
    expect(decodeFile(text('a\nb\n'))).toEqual({
      binary: false,
      content: 'a\nb\n',
      encoding: 'utf-8',
      bom: false,
      eol: 'lf',
      lossy: false,
    });
  });

  it('keeps CRLF in the content and reports it', () => {
    const d = decodeFile(text('a\r\nb\r\n'));
    expect(d.content).toBe('a\r\nb\r\n');
    expect(d.eol).toBe('crlf');
  });

  it('reports mixed endings and no endings', () => {
    expect(decodeFile(text('a\r\nb\n')).eol).toBe('mixed');
    expect(decodeFile(text('abc')).eol).toBe('none');
  });

  it('treats an empty file as empty UTF-8 text', () => {
    expect(decodeFile(new Uint8Array(0))).toMatchObject({
      binary: false,
      content: '',
      encoding: 'utf-8',
      eol: 'none',
    });
  });

  it('strips and reports a UTF-8 BOM', () => {
    const d = decodeFile(bytes(0xef, 0xbb, 0xbf, 0x68, 0x69));
    expect(d).toMatchObject({ content: 'hi', bom: true, encoding: 'utf-8' });
  });

  it('decodes UTF-16 with a BOM in both byte orders', () => {
    expect(decodeFile(bytes(0xff, 0xfe, 0x68, 0, 0x69, 0))).toMatchObject({
      content: 'hi',
      encoding: 'utf-16le',
      bom: true,
    });
    expect(decodeFile(bytes(0xfe, 0xff, 0, 0x68, 0, 0x69))).toMatchObject({
      content: 'hi',
      encoding: 'utf-16be',
      bom: true,
    });
  });

  it('falls back to latin1 for bytes that are not UTF-8', () => {
    const d = decodeFile(bytes(0x63, 0x61, 0x66, 0xe9));
    expect(d).toMatchObject({ content: 'café', encoding: 'latin1', lossy: false });
  });

  it('honours an encoding hint that decodes losslessly', () => {
    const d = decodeFile(bytes(0xc3, 0xa9), 'latin1');
    expect(d.encoding).toBe('latin1');
    expect(d.content).toBe('Ã©');
  });

  it('marks NUL-bearing data as binary with empty content', () => {
    expect(decodeFile(bytes(0x50, 0x4b, 0, 3, 4, 0, 0))).toEqual({
      binary: true,
      content: '',
      encoding: 'binary',
      bom: false,
      eol: 'none',
      lossy: false,
    });
  });

  it('reads BOM-less UTF-16 whose code units look like control bytes as binary (the safe outcome)', () => {
    // U+0E01 as UTF-16BE is 0E 01: no BOM, no NUL, mostly control bytes.
    expect(decodeFile(bytes(0x0e, 0x01, 0x0e, 0x02), 'utf-16be').binary).toBe(true);
  });

  it('decodes astral characters and combining marks intact', () => {
    const s = 'á 😀 日本語 Ünï\n';
    expect(decodeFile(text(s)).content).toBe(s);
  });

  it('reports lossy decoding of UTF-16 with a dangling byte', () => {
    expect(decodeFile(bytes(0xff, 0xfe, 0x68, 0, 0x69)).lossy).toBe(true);
  });
});

describe('encodeContent', () => {
  const enc = (content: string, o: Partial<Parameters<typeof encodeContent>[1]> = {}) =>
    encodeContent(content, { encoding: 'utf-8', eol: 'keep', bom: false, ...o });

  it('encodes UTF-8 without a BOM by default and with one on request', () => {
    expect(enc('hi')).toEqual({ ok: true, value: text('hi') });
    expect(enc('hi', { bom: true })).toEqual({
      ok: true,
      value: bytes(0xef, 0xbb, 0xbf, 0x68, 0x69),
    });
  });

  it('rewrites endings to LF or CRLF and leaves them with keep', () => {
    expect(enc('a\r\nb\nc', { eol: 'lf' })).toEqual({ ok: true, value: text('a\nb\nc') });
    expect(enc('a\r\nb\nc', { eol: 'crlf' })).toEqual({ ok: true, value: text('a\r\nb\r\nc') });
    expect(enc('a\r\nb\nc', { eol: 'keep' })).toEqual({ ok: true, value: text('a\r\nb\nc') });
  });

  it('encodes UTF-16 in both byte orders with and without a BOM', () => {
    expect(enc('hi', { encoding: 'utf-16le', bom: true })).toEqual({
      ok: true,
      value: bytes(0xff, 0xfe, 0x68, 0, 0x69, 0),
    });
    expect(enc('hi', { encoding: 'utf-16be' })).toEqual({
      ok: true,
      value: bytes(0, 0x68, 0, 0x69),
    });
  });

  it('encodes latin1 and never writes a BOM for it', () => {
    expect(enc('café', { encoding: 'latin1', bom: true })).toEqual({
      ok: true,
      value: bytes(0x63, 0x61, 0x66, 0xe9),
    });
  });

  it('refuses characters latin1 cannot hold instead of substituting them', () => {
    const r = enc('日本', { encoding: 'latin1' });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('InvalidArgument');
      expect(r.error.message.key).toBe('files.unencodable');
    }
    expect(enc('a😀', { encoding: 'latin1' }).ok).toBe(false);
  });

  it('refuses unpaired surrogates in every Unicode encoding, accepts valid pairs', () => {
    for (const encoding of ['utf-8', 'utf-16le', 'utf-16be'] as const) {
      expect(enc('a\ud800b', { encoding }).ok).toBe(false);
      expect(enc('a\udc00', { encoding }).ok).toBe(false);
      expect(enc('\ud800', { encoding }).ok).toBe(false);
      expect(enc('a😀b', { encoding }).ok).toBe(true);
    }
  });

  it('encodes an empty string', () => {
    expect(enc('')).toEqual({ ok: true, value: new Uint8Array(0) });
    expect(enc('', { bom: true })).toEqual({ ok: true, value: bytes(0xef, 0xbb, 0xbf) });
  });

  it('handles a very large text', () => {
    const big = 'line\n'.repeat(1_000_000);
    const r = enc(big, { eol: 'crlf' });
    expect(r.ok && r.value.length).toBe(6_000_000);
  });
});
