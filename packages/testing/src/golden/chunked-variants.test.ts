import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { bytesEqual, concatBytes, utf8 } from '../internal/bytes.js';

import { DEFAULT_CHUNK_SEED, chunkedVariants, mulberry32 } from './chunked-variants.js';

const all = (bytes: Uint8Array, seed?: number): (readonly Uint8Array[])[] => [
  ...chunkedVariants(bytes, seed),
];

describe('chunkedVariants', () => {
  it('starts with the whole input, then one byte per chunk', () => {
    const bytes = utf8('abcd');
    const v = all(bytes);
    expect(v[0]).toEqual([bytes]);
    expect(v[1]?.map((c) => c.length)).toEqual([1, 1, 1, 1]);
  });

  it('covers every two-chunk split of small inputs', () => {
    const bytes = utf8('abcdef');
    const splits = all(bytes)
      .filter((v) => v.length === 2 && v.every((c) => c.length > 0))
      .map((v) => v[0]?.length);
    expect(new Set(splits)).toEqual(new Set([1, 2, 3, 4, 5]));
  });

  it('includes empty chunks around and inside the input', () => {
    const v = all(utf8('xyz'));
    expect(v.some((c) => c.length === 3 && c[0]?.length === 0 && c[2]?.length === 0)).toBe(true);
    expect(v.some((c) => c.length === 3 && c[1]?.length === 0)).toBe(true);
  });

  it('every variant concatenates back to the input (property)', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 700 }), fc.integer(), (bytes, seed) => {
        for (const v of chunkedVariants(bytes, seed)) {
          expect(bytesEqual(concatBytes(v), bytes)).toBe(true);
        }
      }),
      { numRuns: 60 },
    );
  });

  it('random variants depend on the seed and are deterministic', () => {
    const bytes = new Uint8Array(300).map((_, i) => i & 0xff);
    const shape = (seed: number): string =>
      JSON.stringify(all(bytes, seed).map((v) => v.map((c) => c.length)));
    expect(shape(1)).toBe(shape(1));
    expect(shape(1)).not.toBe(shape(2));
    expect(shape(DEFAULT_CHUNK_SEED)).toBe(
      JSON.stringify(all(bytes).map((v) => v.map((c) => c.length))),
    );
  });

  it('includes random chunkings with sizes other than the fixed ones', () => {
    const bytes = new Uint8Array(200);
    const sizes = new Set(all(bytes).flatMap((v) => v.map((c) => c.length)));
    expect(sizes.has(0)).toBe(true);
    expect([...sizes].some((s) => ![0, 1, 2, 3, 7, 64, 200].includes(s))).toBe(true);
  });

  it('samples split points for large inputs instead of enumerating them', () => {
    const bytes = new Uint8Array(100_000);
    const v = all(bytes);
    expect(v.length).toBeLessThan(200);
    expect(v.every((c) => concatBytes(c).length === bytes.length)).toBe(true);
  });

  it('handles empty and one-byte inputs', () => {
    const empty = all(new Uint8Array(0));
    expect(empty).toContainEqual([]);
    expect(empty.every((v) => concatBytes(v).length === 0)).toBe(true);
    const one = all(new Uint8Array([7]));
    expect(one.every((v) => bytesEqual(concatBytes(v), new Uint8Array([7])))).toBe(true);
  });

  it('chunks are copies of the input', () => {
    const bytes = utf8('abc');
    const [first] = all(bytes);
    first?.[0]?.fill(0);
    expect(new TextDecoder().decode(bytes)).toBe('abc');
  });

  it('mulberry32 yields values in [0, 1)', () => {
    const r = mulberry32(42);
    for (let i = 0; i < 1000; i++) {
      const x = r();
      expect(x).toBeGreaterThanOrEqual(0);
      expect(x).toBeLessThan(1);
    }
  });
});
