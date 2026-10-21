/** Property tests of the wire schemas and DTO helpers. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { redactedJson, toJson } from './dto.js';
import { hasControl, remoteSchemas } from './schemas.js';

const m = remoteSchemas.methods;
const repoId = 'r-1';

describe('name and URL schemas', () => {
  it('accept every control-free name that does not start with a dash (within bounds)', () => {
    fc.assert(
      fc.property(
        fc
          .string({ minLength: 1, maxLength: 255, unit: 'binary' })
          .filter((s) => !hasControl(s) && !s.startsWith('-')),
        (name) => m['remote.rename'].params.safeParse({ repoId, from: name, to: 'x' }).success,
      ),
    );
  });

  it('refuse every name with a leading dash or a control character', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 40 }),
        fc.constantFrom('-', '\0', '\n', '\r', '\t', '\x1f', '\x7f'),
        fc.string({ maxLength: 40 }),
        fc.boolean(),
        (a, bad, b, leading) => {
          const name = leading && bad === '-' ? `-${a}${b}` : `${a}${bad === '-' ? '' : bad}${b}`;
          fc.pre(name.length > 0 && (name.startsWith('-') || hasControl(name)));
          return !m['remote.add'].params.safeParse({ repoId, name, url: 'https://h/r' }).success;
        },
      ),
    );
  });

  it('refuse every URL with a control character or a leading dash', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 100 }),
        fc.string({ maxLength: 100 }),
        fc.constantFrom('\0', '\n', '\r', '\t', '\x1f', '\x7f', 'DASH'),
        (a, b, bad) => {
          const url = bad === 'DASH' ? `-${a}${b}` : `${a}${bad}${b}`;
          return !m['remote.setUrl'].params.safeParse({ repoId, name: 'o', url }).success;
        },
      ),
    );
  });

  it('never throw whatever the input', () => {
    fc.assert(
      fc.property(fc.anything(), (v) => {
        for (const spec of Object.values(m)) {
          spec.params.safeParse(v);
          spec.result.safeParse(v);
        }
        return true;
      }),
      { numRuns: 200 },
    );
  });
});

describe('toJson / redactedJson', () => {
  it('always produce a value that survives JSON.stringify unchanged', () => {
    fc.assert(
      fc.property(
        fc.anything({ withBigInt: true, withNullPrototype: true, withBoxedValues: true }),
        (v) => {
          const j = toJson(v);
          expect(JSON.parse(JSON.stringify(j))).toEqual(j);
        },
      ),
    );
  });

  it('are idempotent', () => {
    fc.assert(
      fc.property(fc.jsonValue(), (v) => {
        expect(toJson(toJson(v))).toEqual(toJson(v));
        expect(redactedJson(redactedJson(v))).toEqual(redactedJson(v));
      }),
    );
  });

  it('never leave a URL password in any string of the value', () => {
    fc.assert(
      fc.property(
        fc.stringMatching(/^[a-z0-9]{8,16}$/),
        fc.string({ maxLength: 20 }),
        (pw, tail) => {
          const text = JSON.stringify(redactedJson({ a: [`https://u:${pw}@h.test/${tail}`] }));
          return !text.includes(`:${pw}@`);
        },
      ),
    );
  });
});
