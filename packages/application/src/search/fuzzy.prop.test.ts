import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { foldText, fuzzyMatch, isSubsequence, queryTokens } from './fuzzy.js';

const text = fc.string({ maxLength: 80, unit: 'binary' });
const word = fc.stringMatching(/^[a-zA-Z0-9_./-]{1,6}$/);
const path = fc.array(word, { minLength: 1, maxLength: 6 }).map((p) => p.join('/'));

describe('fuzzyMatch properties', () => {
  it('foldText preserves length and is idempotent', () => {
    fc.assert(
      fc.property(text, (s) => {
        const f = foldText(s);
        expect(f).toHaveLength(s.length);
        expect(foldText(f)).toBe(f);
      }),
    );
  });

  it('a match exists exactly when the query is a subsequence, and ranges spell the query', () => {
    fc.assert(
      fc.property(path, word, (t, q) => {
        const r = fuzzyMatch(t, queryTokens(q));
        const tokens = queryTokens(q);
        const expected = tokens.every((tok) => isSubsequence(tok.folded, foldText(t)));
        expect(r !== undefined).toBe(expected);
        if (r !== undefined) {
          // Each token is a subsequence of the highlighted characters (tokens may share them).
          const covered = r.ranges.map(([s, e]) => foldText(t.slice(s, e))).join('');
          for (const tok of tokens) expect(isSubsequence(tok.folded, covered)).toBe(true);
          for (const [s, e] of r.ranges) {
            expect(s).toBeGreaterThanOrEqual(0);
            expect(e).toBeLessThanOrEqual(t.length);
            expect(s).toBeLessThan(e);
          }
          // Sorted and not touching.
          r.ranges.forEach((range, i) => {
            const next = r.ranges[i + 1];
            if (next !== undefined) expect(range[1]).toBeLessThan(next[0]);
          });
        }
      }),
    );
  });

  it('is case insensitive', () => {
    fc.assert(
      fc.property(path, word, (t, q) => {
        const a = fuzzyMatch(t, queryTokens(q.toLowerCase()));
        const b = fuzzyMatch(t, queryTokens(q.toUpperCase()));
        expect(a !== undefined).toBe(b !== undefined);
      }),
    );
  });

  it('a text always matches itself and a prefix of itself', () => {
    fc.assert(
      fc.property(path, fc.nat(10), (t, cut) => {
        const prefix = t.slice(0, Math.max(1, cut));
        if (/\s/.test(prefix)) return;
        expect(fuzzyMatch(t, queryTokens(t))).toBeDefined();
        expect(fuzzyMatch(t, queryTokens(prefix))).toBeDefined();
      }),
    );
  });

  it('an exact match outscores the same query matching a longer text with a prefix', () => {
    fc.assert(
      fc.property(word, word, (a, b) => {
        fc.pre(!/\s/.test(a + b));
        const exact = fuzzyMatch(a, queryTokens(a))?.score ?? 0;
        const longer = fuzzyMatch(`${a}${b}`, queryTokens(a))?.score ?? 0;
        expect(exact).toBeGreaterThanOrEqual(longer);
      }),
    );
  });

  it('never throws on arbitrary text and queries', () => {
    fc.assert(
      fc.property(text, text, (t, q) => {
        const r = fuzzyMatch(t, queryTokens(q));
        for (const [s, e] of r?.ranges ?? []) {
          expect(s).toBeLessThan(e);
          expect(e).toBeLessThanOrEqual(t.length);
        }
      }),
      { numRuns: 300 },
    );
  });
});
