import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { engineHas, type WriteEngine } from '../index.js';

import { makeEngine, readKeys, writeKeys } from './__fixtures__/engine-stub.js';

const arbWriteSubset = fc.subarray([...writeKeys]);

describe('engineHas (properties)', () => {
  it('reports exactly the provided write ports, and always the read ports', () => {
    fc.assert(
      fc.property(arbWriteSubset, (provided: (keyof WriteEngine)[]) => {
        const engine = makeEngine(provided);
        for (const key of writeKeys) {
          expect(engineHas(engine, key)).toBe(provided.includes(key));
        }
        for (const key of readKeys) expect(engineHas(engine, key)).toBe(true);
      }),
    );
  });

  it('is monotonic: adding ports never removes a capability', () => {
    fc.assert(
      fc.property(arbWriteSubset, arbWriteSubset, (a, b) => {
        const small = makeEngine(a);
        const large = makeEngine([...a, ...b]);
        for (const key of writeKeys) {
          if (engineHas(small, key)) expect(engineHas(large, key)).toBe(true);
        }
      }),
    );
  });
});
