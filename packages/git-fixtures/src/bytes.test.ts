import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { deterministicBytes, hashString, seededRandom, toCrlf } from './bytes.js';

describe('deterministicBytes', () => {
  it('returns exactly the requested size, including 0 and sizes not divisible by 4', () => {
    for (const n of [0, 1, 2, 3, 4, 5, 1023, 4097])
      expect(deterministicBytes(n).byteLength).toBe(n);
  });

  it('is deterministic per seed and differs between seeds', () => {
    expect(deterministicBytes(64, 7)).toEqual(deterministicBytes(64, 7));
    expect(deterministicBytes(64, 7)).not.toEqual(deterministicBytes(64, 8));
  });

  it('survives the degenerate seed 0', () => {
    expect(new Set(deterministicBytes(256, 0)).size).toBeGreaterThan(50);
  });

  it('rejects invalid sizes', () => {
    expect(() => deterministicBytes(-1)).toThrow(RangeError);
    expect(() => deterministicBytes(1.5)).toThrow(RangeError);
  });

  it('property: a prefix of a longer buffer equals the shorter buffer', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: 0, max: 600 }),
        fc.integer({ min: 0, max: 600 }),
        fc.integer(),
        (a, b, seed) => {
          const [short, long] = a <= b ? [a, b] : [b, a];
          expect(deterministicBytes(long, seed).subarray(0, short)).toEqual(
            deterministicBytes(short, seed),
          );
        },
      ),
    );
  });
});

describe('toCrlf', () => {
  it('converts LF and keeps CRLF as is', () => {
    expect(toCrlf('a\nb\r\nc')).toBe('a\r\nb\r\nc');
  });

  it('property: idempotent and no bare LF remains', () => {
    fc.assert(
      fc.property(fc.string(), (s) => {
        const once = toCrlf(s);
        expect(toCrlf(once)).toBe(once);
        expect(/(?<!\r)\n/.test(once)).toBe(false);
      }),
    );
  });
});

describe('hashString and seededRandom', () => {
  it('hashString is stable and sensitive to input', () => {
    expect(hashString('a')).toBe(hashString('a'));
    expect(hashString('a')).not.toBe(hashString('b'));
    expect(hashString('')).toBe(0x811c9dc5);
  });

  it('seededRandom repeats per seed and stays within [0, 1)', () => {
    const a = seededRandom(5);
    const b = seededRandom(5);
    for (let i = 0; i < 1000; i++) {
      const x = a();
      expect(x).toBe(b());
      expect(x).toBeGreaterThanOrEqual(0);
      expect(x).toBeLessThan(1);
    }
  });
});
