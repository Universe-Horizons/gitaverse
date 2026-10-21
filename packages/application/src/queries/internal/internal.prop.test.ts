import { createHash } from 'node:crypto';

import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { decodeCursor, encodeCursor, parseCount } from './cursor.js';
import { sha256, sha256Hex } from './sha256.js';

describe('sha256', () => {
  it('matches node:crypto for any bytes (including block-boundary lengths)', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 300 }), (bytes) => {
        const expected = createHash('sha256').update(bytes).digest('hex');
        const actual = [...sha256(bytes)].map((b) => b.toString(16).padStart(2, '0')).join('');
        expect(actual).toBe(expected);
      }),
    );
    for (const len of [55, 56, 63, 64, 65, 119, 120, 128]) {
      const bytes = new Uint8Array(len).fill(0x61);
      expect([...sha256(bytes)].map((b) => b.toString(16).padStart(2, '0')).join('')).toBe(
        createHash('sha256').update(bytes).digest('hex'),
      );
    }
  });

  it('hashes the UTF-8 encoding of text (unicode included)', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary' }), (text) => {
        expect(sha256Hex(text)).toBe(createHash('sha256').update(text, 'utf8').digest('hex'));
      }),
    );
    expect(sha256Hex('')).toBe('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855');
  });
});

describe('cursor round trip', () => {
  it('decode(encode(parts)) == parts for valid parts', () => {
    const part = fc.stringMatching(/^[A-Za-z0-9_-]{1,40}$/);
    fc.assert(
      fc.property(
        fc.array(fc.oneof(part, fc.nat().map(String)), { minLength: 1, maxLength: 5 }),
        (parts) => {
          expect(decodeCursor(encodeCursor('tag1', parts), 'tag1', parts.length)).toEqual({
            ok: true,
            value: parts,
          });
        },
      ),
    );
  });

  it('parseCount inverts String for safe non-negative integers below 10^15', () => {
    fc.assert(
      fc.property(fc.integer({ min: 0, max: 999_999_999_999_999 }), (n) => {
        expect(parseCount(String(n))).toBe(n);
      }),
    );
  });

  it('decoding arbitrary text never throws', () => {
    fc.assert(
      fc.property(fc.string(), fc.nat({ max: 4 }), (text, arity) => {
        const r = decodeCursor(text, 'tag1', arity);
        if (r.ok) expect(r.value).toHaveLength(arity);
      }),
    );
  });
});
