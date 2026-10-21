import { describe, expect, it } from 'vitest';

import { sniffMime } from './index.js';

const bytes = (...n: number[]): Uint8Array => Uint8Array.from(n);
const text = (s: string): Uint8Array => new TextEncoder().encode(s);
const padded = (head: number[], len = 64): Uint8Array => {
  const b = new Uint8Array(len);
  b.set(head);
  return b;
};

describe('sniffMime', () => {
  it('detects PNG, JPEG, GIF87a/89a, WebP', () => {
    expect(sniffMime(padded([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))).toBe('image/png');
    expect(sniffMime(padded([0xff, 0xd8, 0xff, 0xe0]))).toBe('image/jpeg');
    expect(sniffMime(text('GIF87a......'))).toBe('image/gif');
    expect(sniffMime(text('GIF89a......'))).toBe('image/gif');
    expect(sniffMime(text('RIFF\u0001\u0002\u0003\u0004WEBPVP8 '))).toBe('image/webp');
  });
  it('does not confuse other RIFF containers with WebP', () => {
    expect(sniffMime(text('RIFF\u0001\u0002\u0003\u0004WAVEfmt '))).toBeUndefined();
  });
  it('detects BMP only with a plausible DIB header, ICO, TIFF and AVIF', () => {
    const bmp = padded([0x42, 0x4d], 30);
    bmp[14] = 40;
    expect(sniffMime(bmp)).toBe('image/bmp');
    expect(
      sniffMime(text('BM is a text file starting with BM, nothing more here')),
    ).toBeUndefined();
    expect(sniffMime(text('BM'))).toBeUndefined();
    expect(sniffMime(bytes(0, 0, 1, 0, 2, 0, 0, 0))).toBe('image/x-icon');
    expect(sniffMime(bytes(0, 0, 1, 0, 0, 0, 0, 0))).toBeUndefined();
    expect(sniffMime(bytes(0x49, 0x49, 0x2a, 0))).toBe('image/tiff');
    expect(sniffMime(bytes(0x4d, 0x4d, 0, 0x2a))).toBe('image/tiff');
    expect(sniffMime(text('\u0000\u0000\u0000 ftypavif'))).toBe('image/avif');
    expect(sniffMime(text('\u0000\u0000\u0000 ftypavis'))).toBe('image/avif');
    expect(sniffMime(text('\u0000\u0000\u0000 ftypisom'))).toBeUndefined();
  });
  it('detects SVG with and without prolog, BOM and path', () => {
    expect(sniffMime(text('<svg xmlns="http://www.w3.org/2000/svg"></svg>'))).toBe('image/svg+xml');
    expect(
      sniffMime(
        text('<?xml version="1.0"?>\n<!-- c -->\n<!DOCTYPE svg PUBLIC "x" "y">\n<svg width="1"/>'),
      ),
    ).toBe('image/svg+xml');
    expect(sniffMime(text('﻿<SVG></SVG>'))).toBe('image/svg+xml');
    expect(sniffMime(text('<svg:svg xmlns:svg="x"/>'))).toBe('image/svg+xml');
    expect(
      sniffMime(text('<!DOCTYPE svg [ <!ENTITY ns "http://www.w3.org/2000/svg"> ]>\n<svg/>')),
    ).toBe('image/svg+xml');
  });
  it('rejects svg lookalikes', () => {
    expect(sniffMime(text('<svgfoo/>'))).toBeUndefined();
    expect(sniffMime(text('<html><body><svg></svg></body></html>'))).toBeUndefined();
    expect(sniffMime(text('this mentions <svg> in prose'))).toBeUndefined();
  });
  it('accepts svg after other content only when the path says .svg', () => {
    const doc = text('<html><svg></svg></html>');
    expect(sniffMime(doc, 'icons/a.svg')).toBe('image/svg+xml');
    expect(sniffMime(doc, 'icons/a.txt')).toBeUndefined();
    expect(sniffMime(doc, 'a.svgz')).toBeUndefined();
  });
  it('sniffs extensionless and mislabelled images by content', () => {
    const png = padded([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    expect(sniffMime(png, 'LICENSE')).toBe('image/png');
    expect(sniffMime(png, 'photo.jpg')).toBe('image/png');
    expect(sniffMime(png, 'dir with spaces/img')).toBe('image/png');
  });
  it('returns undefined for text, empty and truncated input', () => {
    expect(sniffMime(text('hello'))).toBeUndefined();
    expect(sniffMime(new Uint8Array())).toBeUndefined();
    expect(sniffMime(bytes(0x89, 0x50))).toBeUndefined();
    expect(sniffMime(bytes(0xff, 0xd8))).toBeUndefined();
    expect(sniffMime(text('GIF8'))).toBeUndefined();
  });
  it('does not call binary data with NULs svg', () => {
    expect(sniffMime(bytes(0, 0x3c, 0x73, 0x76, 0x67))).toBeUndefined();
  });
});
