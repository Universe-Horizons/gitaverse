import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { detectEol, normalizeEol } from './index.js';

const eolSoup = fc.string({ unit: fc.constantFrom('a', ' ', '\n', '\r', '\r\n') });

describe('normalizeEol properties', () => {
  it('is idempotent and the result detects as the requested style or none', () => {
    fc.assert(
      fc.property(eolSoup, fc.constantFrom('lf', 'crlf'), (t, eol) => {
        const once = normalizeEol(t, eol);
        expect(normalizeEol(once, eol)).toBe(once);
        const detected = detectEol(once);
        expect(detected === eol || detected === 'none').toBe(true);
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
  it('never changes the number of LFs', () => {
    fc.assert(
      fc.property(eolSoup, fc.constantFrom('lf', 'crlf'), (t, eol) => {
        const count = (s: string): number => s.split('\n').length - 1;
        expect(count(normalizeEol(t, eol))).toBe(count(t));
      }),
    );
  });
});
