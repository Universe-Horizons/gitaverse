/** The fingerprint is deterministic, length-aware and sensitive to every byte. */
import { describe, expect, it } from 'vitest';

import { fingerprint } from './fingerprint.js';

const enc = (s: string): Uint8Array => new TextEncoder().encode(s);

describe('fingerprint', () => {
  it('is deterministic and has the documented shape', () => {
    expect(fingerprint(enc('hello'))).toBe(fingerprint(enc('hello')));
    expect(fingerprint(enc('hello'))).toMatch(/^[0-9a-f]+:[0-9a-f]{16}$/);
  });

  it('starts with the length in hex', () => {
    expect(fingerprint(new Uint8Array(255)).startsWith('ff:')).toBe(true);
    expect(fingerprint(new Uint8Array(0)).startsWith('0:')).toBe(true);
  });

  it('tells apart empty input, zero bytes of different lengths and one flipped bit', () => {
    const seen = new Set([
      fingerprint(new Uint8Array(0)),
      fingerprint(new Uint8Array(1)),
      fingerprint(new Uint8Array(2)),
      fingerprint(enc('a')),
      fingerprint(enc('b')),
      fingerprint(enc('ab')),
      fingerprint(enc('ba')),
    ]);
    expect(seen.size).toBe(7);
  });

  it('does not depend on the buffer offset', () => {
    const base = enc('xxhelloxx');
    expect(fingerprint(base.subarray(2, 7))).toBe(fingerprint(enc('hello')));
  });

  it('handles a large buffer', () => {
    const big = new Uint8Array(8 * 1024 * 1024).fill(7);
    const a = fingerprint(big);
    big[big.length - 1] = 8;
    expect(fingerprint(big)).not.toBe(a);
  });
});
