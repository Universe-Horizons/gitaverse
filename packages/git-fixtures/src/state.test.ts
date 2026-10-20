import { createHash } from 'node:crypto';

import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { blobOid } from './state.js';

describe('blobOid', () => {
  it('matches git for the empty blob and for "hello\\n"', () => {
    expect(blobOid(new Uint8Array(), 'sha1')).toBe('e69de29bb2d1d6434b8b29ae775ad8c2e48c5391');
    expect(blobOid(Buffer.from('hello\n'), 'sha1')).toBe(
      'ce013625030ba8dba906f756967f9e9ca394464a',
    );
  });

  it('uses sha256 with 64 hex digits when asked', () => {
    expect(blobOid(Buffer.from('hello\n'), 'sha256')).toMatch(/^[0-9a-f]{64}$/);
    expect(blobOid(new Uint8Array(), 'sha256')).toBe(
      '473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813',
    );
  });

  it('property: equals sha1 over the git blob header plus content', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 300 }), (bytes) => {
        const expected = createHash('sha1')
          .update(`blob ${String(bytes.length)}\0`)
          .update(bytes)
          .digest('hex');
        expect(blobOid(bytes, 'sha1')).toBe(expected);
      }),
    );
  });
});
