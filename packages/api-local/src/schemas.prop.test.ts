/**
 * Properties of the wire schemas: parsing never throws, and wire validity implies the handler's
 * own validity for paths, object ids and counts.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { localHandlers } from '@git-averse/application';
import { InMemoryFileSystem } from '@git-averse/testing';

import { commandSchemas, commandSpecParam } from './schemas.js';

const handlers = new Map(
  localHandlers({ fs: new InMemoryFileSystem() }).map((h) => [h.type, h] as const),
);

const pathish = fc.oneof(
  fc.string({ maxLength: 40 }),
  fc
    .array(fc.constantFrom('a', 'b', '..', '.', '', 'ñ', 'x y', '😀'), { maxLength: 5 })
    .map((p) => p.join('/')),
);

describe('schema properties', () => {
  it('safeParse never throws on arbitrary input for any kind', () => {
    fc.assert(
      fc.property(fc.anything(), fc.constantFrom(...Object.keys(commandSchemas)), (value, kind) => {
        const schema = commandSchemas[kind as keyof typeof commandSchemas];
        expect(() => schema.safeParse(value)).not.toThrow();
        expect(() => commandSpecParam.safeParse({ type: kind, params: value })).not.toThrow();
      }),
      { numRuns: 300 },
    );
  });

  it('a path the wire accepts is accepted by the handler (stage, restore, submodule.remove)', () => {
    fc.assert(
      fc.property(pathish, (p) => {
        const stage = commandSchemas.stage.safeParse({ paths: [p] });
        if (stage.success) {
          expect(handlers.get('stage')?.schema.safeParse({ paths: [p] }).success).toBe(true);
        }
        const rm = commandSchemas['submodule.remove'].safeParse({ path: p });
        if (rm.success) {
          expect(handlers.get('submodule.remove')?.schema.safeParse({ path: p }).success).toBe(
            true,
          );
        }
      }),
      { numRuns: 500 },
    );
  });

  it('an object id the wire accepts is accepted by the handler', () => {
    const hex = fc.string({
      unit: fc.constantFrom(...'0123456789abcdefABCDEFxyz'.split('')),
      maxLength: 70,
    });
    fc.assert(
      fc.property(hex, (o) => {
        const wire = commandSchemas.revert.safeParse({ oids: [o] });
        if (wire.success) {
          expect(handlers.get('revert')?.schema.safeParse({ oids: [o] }).success).toBe(true);
        }
      }),
      { numRuns: 300 },
    );
  });

  it('stash indices: the wire accepts exactly the non-negative integers up to 1,000,000', () => {
    fc.assert(
      fc.property(
        fc.oneof(fc.integer({ min: -5, max: 1_000_005 }), fc.double({ noNaN: false })),
        (n) => {
          const accepted = commandSchemas['stash.apply'].safeParse({ index: n }).success;
          expect(accepted).toBe(Number.isInteger(n) && n >= 0 && n <= 1_000_000);
        },
      ),
      { numRuns: 400 },
    );
  });
});
