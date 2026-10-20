import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { detectEol, normalizeEol } from './index.js';

describe('detectEol', () => {
  it.each([
    ['', 'none'],
    ['no newline', 'none'],
    ['a\nb\n', 'lf'],
    ['a\r\nb\r\n', 'crlf'],
    ['a\r\nb\n', 'mixed'],
    ['a\nb\r\n', 'mixed'],
    ['\n', 'lf'],
    ['\r\n', 'crlf'],
    ['a\rb', 'none'],
    ['\r\r\n', 'crlf'],
  ] as const)('detects %j as %s', (text, expected) => {
    expect(detectEol(text)).toBe(expected);
  });
  it('handles huge inputs', () => {
    expect(detectEol('line\r\n'.repeat(200_000))).toBe('crlf');
    expect(detectEol('line\n'.repeat(200_000) + 'x\r\n')).toBe('mixed');
  });
});

describe('normalizeEol', () => {
  it('converts to lf and crlf', () => {
    expect(normalizeEol('a\r\nb\nc', 'lf')).toBe('a\nb\nc');
    expect(normalizeEol('a\r\nb\nc', 'crlf')).toBe('a\r\nb\r\nc');
  });
  it('collapses repeated CRs before an LF', () => {
    expect(normalizeEol('a\r\r\nb', 'lf')).toBe('a\nb');
    expect(normalizeEol('a\r\r\nb', 'crlf')).toBe('a\r\nb');
  });
  it('leaves lone CR alone and handles empty strings', () => {
    expect(normalizeEol('a\rb', 'crlf')).toBe('a\rb');
    expect(normalizeEol('', 'lf')).toBe('');
  });
  it('is idempotent and produces a single style', () => {
    fc.assert(
      fc.property(fc.string({ unit: fc.constantFrom('a', ' ', '\n', '\r', '\r\n') }), (t) => {
        for (const eol of ['lf', 'crlf'] as const) {
          const once = normalizeEol(t, eol);
          expect(normalizeEol(once, eol)).toBe(once);
          const detected = detectEol(once);
          expect(detected === eol || detected === 'none').toBe(true);
        }
      }),
    );
  });
  it('preserves the text modulo line endings', () => {
    fc.assert(
      fc.property(fc.string(), (t) => {
        expect(normalizeEol(normalizeEol(t, 'crlf'), 'lf')).toBe(normalizeEol(t, 'lf'));
      }),
    );
  });
});
