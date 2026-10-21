import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { OutputBuffer } from './buffer.js';

describe('OutputBuffer properties', () => {
  it('holds a suffix of the input, within the cap, and counts every character', () => {
    fc.assert(
      fc.property(
        fc.array(fc.string({ unit: 'binary' }), { maxLength: 20 }),
        fc.integer({ min: 0, max: 60 }),
        (chunks, cap) => {
          const b = new OutputBuffer(cap);
          for (const c of chunks) b.append(c);
          const all = chunks.join('');
          const snap = b.snapshot();
          expect(snap.length).toBeLessThanOrEqual(cap);
          expect(all.endsWith(snap)).toBe(true);
          expect(b.total).toBe(all.length);
          expect(b.size).toBe(snap.length);
          // At most one extra unit is dropped, to keep a surrogate pair whole.
          if (all.length > cap) expect(snap.length).toBeGreaterThanOrEqual(Math.max(0, cap - 1));
          else expect(snap).toBe(all);
          if (snap.length > 0) {
            const c = snap.charCodeAt(0);
            const startsLow = c >= 0xdc00 && c <= 0xdfff;
            const originalStartsLow = all.length > 0 && all.charCodeAt(0) === c && snap === all;
            expect(startsLow && !originalStartsLow).toBe(false);
          }
        },
      ),
    );
  });
});
