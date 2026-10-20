import { describe, expectTypeOf, it } from 'vitest';

import type { DiffLine } from '../model/index.js';

import type { IntralineInputLine, IntralinePair, WordDiffSegment } from './index.js';
import { intralineDiff } from './index.js';

describe('intralineDiff types', () => {
  it('accepts the domain DiffLine without conversion', () => {
    expectTypeOf<DiffLine>().toExtend<IntralineInputLine>();
    expectTypeOf<readonly DiffLine[]>().toExtend<Parameters<typeof intralineDiff>[0]>();
    expectTypeOf(intralineDiff).returns.toEqualTypeOf<readonly IntralinePair[]>();
  });
  it('exposes read-only pairs with word-diff segments', () => {
    expectTypeOf<IntralinePair['segments']>().toEqualTypeOf<readonly WordDiffSegment[]>();
    expectTypeOf<IntralinePair['delIndex']>().toBeNumber();
    expectTypeOf<IntralinePair['addIndex']>().toBeNumber();
    expectTypeOf<IntralinePair['similarity']>().toBeNumber();
  });
});
