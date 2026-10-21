import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { wordDiff } from './index.js';

const alphabet = fc.string({
  unit: fc.constantFrom('a', 'b', 'c', ' ', '\n', '\r', '_', '(', ')', 'é', '😀', '1'),
});
const tokenizer = fc.constantFrom<'word' | 'char'>('word', 'char');

describe('wordDiff properties', () => {
  it('segments reassemble both inputs exactly', () => {
    fc.assert(
      fc.property(alphabet, alphabet, tokenizer, (a, b, t) => {
        const segs = wordDiff(a, b, { tokenizer: t });
        expect(
          segs
            .filter((s) => s.kind !== 'add')
            .map((s) => s.text)
            .join(''),
        ).toBe(a);
        expect(
          segs
            .filter((s) => s.kind !== 'del')
            .map((s) => s.text)
            .join(''),
        ).toBe(b);
      }),
    );
  });
  it('wordDiff(a, a) has only equal segments', () => {
    fc.assert(
      fc.property(fc.string(), tokenizer, (a, t) => {
        expect(wordDiff(a, a, { tokenizer: t }).every((s) => s.kind === 'equal')).toBe(true);
      }),
    );
  });
  it('never emits empty or adjacent same-kind segments', () => {
    fc.assert(
      fc.property(alphabet, alphabet, (a, b) => {
        const segs = wordDiff(a, b);
        segs.forEach((s, i) => {
          expect(s.text).not.toBe('');
          expect(segs[i - 1]?.kind).not.toBe(s.kind);
        });
      }),
    );
  });
  it('char diff is minimal: edit size equals |a|+|b|-2*LCS', () => {
    const lcs = (x: string[], y: string[]): number => {
      const row = new Array<number>(y.length + 1).fill(0);
      for (const cx of x) {
        let diag = 0;
        for (let j = 1; j <= y.length; j += 1) {
          const up = row[j] ?? 0;
          row[j] = cx === y[j - 1] ? diag + 1 : Math.max(up, row[j - 1] ?? 0);
          diag = up;
        }
      }
      return row[y.length] ?? 0;
    };
    fc.assert(
      fc.property(
        fc.string({ unit: fc.constantFrom('a', 'b', 'c'), maxLength: 30 }),
        fc.string({ unit: fc.constantFrom('a', 'b', 'c'), maxLength: 30 }),
        (a, b) => {
          const segs = wordDiff(a, b, { tokenizer: 'char' });
          const equal = segs
            .filter((s) => s.kind === 'equal')
            .reduce((n, s) => n + s.text.length, 0);
          expect(equal).toBe(lcs(Array.from(a), Array.from(b)));
        },
      ),
    );
  });
  it('is symmetric: swapping inputs swaps add and del lengths', () => {
    fc.assert(
      fc.property(alphabet, alphabet, (a, b) => {
        const total = (k: 'add' | 'del', segs: ReturnType<typeof wordDiff>): number =>
          segs.filter((s) => s.kind === k).reduce((n, s) => n + s.text.length, 0);
        const ab = wordDiff(a, b);
        const ba = wordDiff(b, a);
        expect(total('add', ab) - total('del', ab)).toBe(b.length - a.length);
        expect(total('add', ba) - total('del', ba)).toBe(a.length - b.length);
      }),
    );
  });
});

describe('wordDiff line-anchored path properties', () => {
  // Every line carries a fixed tail so that 1200 lines per side exceed the 100k-character threshold above which
  // wordDiff aligns by lines first; the property asserts that so the test cannot silently fall back to the plain path.
  const line = fc
    .string({ unit: fc.constantFrom('a', 'b', ' ', '_', 'é'), maxLength: 12 })
    .map((s) => `${s} the quick brown fox jumps over the lazy dog`);
  it('reassembles both inputs for large multi-line inputs', () => {
    fc.assert(
      fc.property(
        fc.array(line, { minLength: 1200, maxLength: 1300 }),
        fc.array(fc.tuple(fc.nat(1199), fc.constantFrom('edit', 'drop', 'dup'), line), {
          maxLength: 30,
        }),
        (lines, edits) => {
          const out = lines.slice();
          for (const [i, op, text] of edits) {
            if (op === 'edit') out[i] = text;
            else if (op === 'drop') out.splice(i, 1);
            else out.splice(i, 0, text);
          }
          const a = lines.join('\n');
          const b = out.join('\n');
          expect(a.length + b.length).toBeGreaterThanOrEqual(100_000);
          const segs = wordDiff(a, b);
          expect(
            segs
              .filter((s) => s.kind !== 'add')
              .map((s) => s.text)
              .join(''),
          ).toBe(a);
          expect(
            segs
              .filter((s) => s.kind !== 'del')
              .map((s) => s.text)
              .join(''),
          ).toBe(b);
          if (a === b) expect(segs.every((s) => s.kind === 'equal')).toBe(true);
        },
      ),
    );
  });
});
