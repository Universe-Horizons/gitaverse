import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { sanitize } from './sanitize.js';

describe('sanitize (property)', () => {
  it('always returns JSON-serialisable data that round-trips', () => {
    fc.assert(
      fc.property(
        fc.anything({ withBigInt: true, withDate: true, withObjectString: true }),
        (v) => {
          const out = sanitize(v);
          expect(JSON.parse(JSON.stringify(out))).toEqual(out);
        },
      ),
      { numRuns: 300 },
    );
  });
  it('bounds every string by maxString plus the truncation note', () => {
    fc.assert(
      fc.property(fc.string({ minLength: 0, maxLength: 5000 }), (s) => {
        const out = sanitize(s, { limits: { maxString: 100 } });
        expect(typeof out).toBe('string');
        expect((out as string).length).toBeLessThanOrEqual(100 + 30);
      }),
    );
  });
  it('never leaves a known fake token in the output', () => {
    const token = 'ghp_0123456789abcdefghijklmnopqrstuvwxyz';
    fc.assert(
      fc.property(fc.string({ maxLength: 40 }), fc.string({ maxLength: 40 }), (a, b) => {
        const out = JSON.stringify(sanitize({ log: `${a} token=${token} ${b}`, token }));
        expect(out).not.toContain(token);
      }),
    );
  });
});
