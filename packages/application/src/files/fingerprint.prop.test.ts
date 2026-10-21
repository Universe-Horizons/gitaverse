/** Properties of the fingerprint: determinism and single-byte sensitivity. */
import * as fc from 'fast-check';
import { describe, it } from 'vitest';

import { fingerprint } from './fingerprint.js';

describe('fingerprint properties', () => {
  it('is a function of the bytes only', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 512 }), (bytes) => {
        return fingerprint(bytes) === fingerprint(Uint8Array.from(bytes));
      }),
    );
  });

  it('changes when any single byte changes', () => {
    fc.assert(
      fc.property(
        fc.uint8Array({ minLength: 1, maxLength: 256 }),
        fc.nat(),
        fc.integer({ min: 1, max: 255 }),
        (bytes, at, delta) => {
          const i = at % bytes.length;
          const changed = Uint8Array.from(bytes);
          changed[i] = ((changed[i] ?? 0) + delta) & 0xff;
          return fingerprint(changed) !== fingerprint(bytes);
        },
      ),
    );
  });

  it('changes when a byte is appended', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 256 }), fc.integer({ min: 0, max: 255 }), (b, x) => {
        return fingerprint(Uint8Array.from([...b, x])) !== fingerprint(b);
      }),
    );
  });
});
