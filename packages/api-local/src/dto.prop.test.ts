/** Properties of the DTO conversions: always JSON, never a secret, stable under a round trip. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import { redactedJson, toJson } from './dto.js';

const jsonish: fc.Arbitrary<unknown> = fc.letrec((tie) => ({
  value: fc.oneof(
    { depthSize: 'small' },
    fc.string(),
    fc.double({ noNaN: false }),
    fc.boolean(),
    fc.constant(null),
    fc.constant(undefined),
    fc.bigInt(),
    fc.array(tie('value'), { maxLength: 4 }),
    fc.dictionary(fc.string({ maxLength: 8 }), tie('value'), { maxKeys: 4 }),
  ),
})).value;

describe('toJson', () => {
  it('always yields a value that survives JSON.stringify/parse unchanged', () => {
    fc.assert(
      fc.property(jsonish, (v) => {
        const j = toJson(v);
        expect(JSON.parse(JSON.stringify(j))).toEqual(j);
      }),
      { numRuns: 500 },
    );
  });

  it('is idempotent', () => {
    fc.assert(
      fc.property(jsonish, (v) => {
        const once = toJson(v);
        expect(toJson(once)).toEqual(once);
      }),
      { numRuns: 300 },
    );
  });
});

describe('redactedJson', () => {
  it('never contains a registered secret embedded anywhere in strings', () => {
    const raw = fc.string({
      unit: fc.constantFrom(...'abcdefghijklmnopqrstuvwxyz0123456789'.split('')),
      minLength: 14,
      maxLength: 30,
    });
    fc.assert(
      fc.property(
        raw,
        fc.string({ maxLength: 30 }),
        fc.string({ maxLength: 30 }),
        (s, before, after) => {
          const registered = secret(s);
          const out = JSON.stringify(
            redactedJson({
              params: { text: `${before}${registered}${after}` },
              list: [`x ${registered}`],
            }),
          );
          expect(out).not.toContain(s);
        },
      ),
      { numRuns: 200 },
    );
  });
});
